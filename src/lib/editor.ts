import i18n from "../i18n";
import type {
  EditClip,
  EditProject,
  EditTrack,
  MediaInfo,
  OutputKind,
  Recording,
  TrackKind,
} from "./types";

export const MIN_CLIP_MS = 100;
export const MAX_VIDEO_TRACKS = 8;
export const MAX_AUDIO_TRACKS = 8;
export const MAX_CLIPS = 64;
export const MAX_PROJECT_DURATION_MS = 24 * 60 * 60 * 1000;
export const MIN_VOLUME = 0;
export const MAX_VOLUME = 2;
/** Timeline zoom bounds in px per millisecond (shared by the editor page and the timeline wheel handler). */
export const MIN_PX_PER_MS = 0.002;
export const MAX_PX_PER_MS = 0.4;

const AUDIO_CONTAINERS = new Set(["m4a", "mka", "mp3", "wav", "flac", "ogg", "aac", "opus"]);

export type EditResult = { ok: true; project: EditProject } | { ok: false; error: string };

let idSeq = 0;

export function newId(prefix: string): string {
  idSeq += 1;
  return `${prefix}-${Date.now().toString(36)}-${idSeq}-${Math.random().toString(36).slice(2, 8)}`;
}

export function isAudioOnlyRecording(rec: Pick<Recording, "container">): boolean {
  return AUDIO_CONTAINERS.has((rec.container || "").toLowerCase());
}

export function cloneProject(project: EditProject): EditProject {
  return {
    ...project,
    tracks: project.tracks.map((track) => ({
      ...track,
      clips: track.clips.map((clip) => ({ ...clip })),
    })),
  };
}

export function clipDurationMs(clip: EditClip): number {
  return Math.max(0, clip.sourceEndMs - clip.sourceStartMs);
}

export function clipTimelineEndMs(clip: EditClip): number {
  return clip.timelineStartMs + clipDurationMs(clip);
}

export function projectDurationMs(project: EditProject): number {
  let max = 0;
  for (const track of project.tracks) {
    for (const clip of track.clips) {
      max = Math.max(max, clipTimelineEndMs(clip));
    }
  }
  return max;
}

export function projectClipCount(project: EditProject): number {
  return project.tracks.reduce((sum, track) => sum + track.clips.length, 0);
}

export function countTracks(project: EditProject, kind: TrackKind): number {
  return project.tracks.filter((track) => track.kind === kind).length;
}

export function videoTracks(project: EditProject): EditTrack[] {
  return project.tracks.filter((track) => track.kind === "video");
}

export function audioTracks(project: EditProject): EditTrack[] {
  return project.tracks.filter((track) => track.kind === "audio");
}

/** Display label for a track: V1 (bottom) .. Vn (top), A1 .. An. */
export function trackLabel(project: EditProject, trackId: string): string {
  const track = project.tracks.find((t) => t.id === trackId);
  if (!track) return "";
  const sameKind = project.tracks.filter((t) => t.kind === track.kind);
  const index = sameKind.findIndex((t) => t.id === trackId);
  return `${track.kind === "video" ? "V" : "A"}${index + 1}`;
}

export function findTrack(project: EditProject, trackId: string): EditTrack | null {
  return project.tracks.find((track) => track.id === trackId) ?? null;
}

export function findClip(
  project: EditProject,
  clipId: string,
): { track: EditTrack; clip: EditClip; trackIndex: number; clipIndex: number } | null {
  for (let ti = 0; ti < project.tracks.length; ti += 1) {
    const track = project.tracks[ti];
    const ci = track.clips.findIndex((clip) => clip.id === clipId);
    if (ci >= 0) {
      return { track, clip: track.clips[ci], trackIndex: ti, clipIndex: ci };
    }
  }
  return null;
}

export function newEmptyProject(
  name = i18n.t("editor:validation.untitledProject"),
): EditProject {
  return {
    name,
    width: 1920,
    height: 1080,
    fps: 30,
    tracks: [
      { id: newId("v"), kind: "video", muted: false, volume: 1, clips: [] },
      { id: newId("a"), kind: "audio", muted: false, volume: 1, clips: [] },
    ],
  };
}

export function isTrackCompatible(track: EditTrack, info: MediaInfo): boolean {
  return track.kind === "video" ? info.hasVideo : info.hasAudio;
}

/**
 * Pick the target track for adding a source. Prefers the selected track when compatible,
 * otherwise falls back to the first compatible track (V1 for video, A1 for audio-only).
 */
export function pickDefaultTrack(
  project: EditProject,
  info: MediaInfo,
  selectedTrackId?: string | null,
): EditTrack | null {
  if (selectedTrackId) {
    const selected = findTrack(project, selectedTrackId);
    if (selected && isTrackCompatible(selected, info)) return selected;
  }
  const preferredKind: TrackKind = info.hasVideo ? "video" : "audio";
  return project.tracks.find((track) => track.kind === preferredKind && isTrackCompatible(track, info)) ?? null;
}

function maxTracksError(kind: TrackKind, max: number): string {
  return i18n.t("editor:validation.maxTracks", {
    max,
    kind: i18n.t(kind === "video" ? "editor:validation.kind.video" : "editor:validation.kind.audio"),
  });
}

function checkProjectLimits(project: EditProject): string | null {
  if (countTracks(project, "video") > MAX_VIDEO_TRACKS) {
    return i18n.t("editor:validation.maxVideoTracks", { max: MAX_VIDEO_TRACKS });
  }
  if (countTracks(project, "audio") > MAX_AUDIO_TRACKS) {
    return i18n.t("editor:validation.maxAudioTracks", { max: MAX_AUDIO_TRACKS });
  }
  if (projectClipCount(project) > MAX_CLIPS) {
    return i18n.t("editor:validation.maxClips", { max: MAX_CLIPS });
  }
  if (projectDurationMs(project) > MAX_PROJECT_DURATION_MS) {
    return i18n.t("editor:validation.projectTooLong");
  }
  return null;
}

export function addTrack(project: EditProject, kind: TrackKind): EditResult {
  if (countTracks(project, kind) >= (kind === "video" ? MAX_VIDEO_TRACKS : MAX_AUDIO_TRACKS)) {
    return {
      ok: false,
      error: maxTracksError(kind, kind === "video" ? MAX_VIDEO_TRACKS : MAX_AUDIO_TRACKS),
    };
  }
  const next = cloneProject(project);
  const track: EditTrack = {
    id: newId(kind === "video" ? "v" : "a"),
    kind,
    muted: false,
    volume: 1,
    clips: [],
  };
  if (kind === "video") {
    const lastVideo = next.tracks.map((t) => t.kind).lastIndexOf("video");
    next.tracks.splice(lastVideo + 1, 0, track);
  } else {
    next.tracks.push(track);
  }
  return { ok: true, project: next };
}

export function removeTrack(project: EditProject, trackId: string): EditResult {
  const next = cloneProject(project);
  const index = next.tracks.findIndex((track) => track.id === trackId);
  if (index < 0) return { ok: false, error: i18n.t("editor:validation.trackMissing") };
  next.tracks.splice(index, 1);
  return { ok: true, project: next };
}

export interface SourceForClip {
  recording: Recording;
  info: MediaInfo;
}

export function addClipFromSource(
  project: EditProject,
  source: SourceForClip,
  options: { trackId?: string | null; timelineStartMs?: number | null } = {},
): EditResult {
  const { info } = source;
  if (!info.hasVideo && !info.hasAudio) {
    return { ok: false, error: i18n.t("editor:validation.noMediaStreams") };
  }
  const target = pickDefaultTrack(project, info, options.trackId);
  if (!target) {
    return {
      ok: false,
      error: info.hasVideo
        ? i18n.t("editor:validation.noVideoTrack")
        : i18n.t("editor:validation.noAudioTrack"),
    };
  }
  if (!isTrackCompatible(target, info)) {
    return {
      ok: false,
      error:
        target.kind === "video"
          ? i18n.t("editor:validation.audioOnlyOnVideoTrack")
          : i18n.t("editor:validation.noAudioOnAudioTrack"),
    };
  }
  const durationMs = info.durationMs > 0 ? info.durationMs : source.recording.durationMs;
  if (durationMs < MIN_CLIP_MS) {
    return { ok: false, error: i18n.t("editor:validation.mediaTooShort") };
  }
  const next = cloneProject(project);
  const nextTrack = next.tracks.find((t) => t.id === target.id)!;
  const lastEnd = nextTrack.clips.reduce((max, clip) => Math.max(max, clipTimelineEndMs(clip)), 0);
  const timelineStartMs =
    options.timelineStartMs === null || options.timelineStartMs === undefined
      ? lastEnd
      : Math.max(0, Math.round(options.timelineStartMs));
  const candidate: EditClip = {
    id: newId("clip"),
    sourceId: source.recording.id,
    sourceStartMs: 0,
    sourceEndMs: durationMs,
    timelineStartMs,
    volume: 1,
    muted: false,
    opacity: 1,
  };
  if (!canPlaceClip(nextTrack, candidate, candidate.id)) {
    return { ok: false, error: i18n.t("editor:validation.overlap") };
  }
  nextTrack.clips.push(candidate);
  nextTrack.clips.sort((a, b) => a.timelineStartMs - b.timelineStartMs);
  const limitError = checkProjectLimits(next);
  if (limitError) return { ok: false, error: limitError };
  return { ok: true, project: next };
}

export function canPlaceClip(track: EditTrack, clip: EditClip, ignoreClipId?: string): boolean {
  const start = clip.timelineStartMs;
  const end = start + clipDurationMs(clip);
  if (start < 0 || clipDurationMs(clip) < MIN_CLIP_MS) return false;
  return track.clips.every((other) => {
    if (other.id === ignoreClipId) return true;
    const otherStart = other.timelineStartMs;
    const otherEnd = otherStart + clipDurationMs(other);
    return end <= otherStart || start >= otherEnd;
  });
}

/** Clamp a move start to the nearest valid gap on a track, or null when no gap fits. */
export function clampClipStart(
  track: EditTrack,
  clipId: string,
  desiredStartMs: number,
  durationMs: number,
): number | null {
  const others = track.clips
    .filter((c) => c.id !== clipId)
    .map((c) => ({ start: c.timelineStartMs, end: clipTimelineEndMs(c) }))
    .sort((a, b) => a.start - b.start);
  const gaps: Array<[number, number]> = [];
  let cursor = 0;
  for (const other of others) {
    if (other.start - cursor >= durationMs) gaps.push([cursor, other.start - durationMs]);
    cursor = Math.max(cursor, other.end);
  }
  gaps.push([cursor, Number.POSITIVE_INFINITY]);
  let best: number | null = null;
  let bestDist = Number.POSITIVE_INFINITY;
  for (const [lo, hi] of gaps) {
    const clamped = Math.min(Math.max(desiredStartMs, lo), hi);
    const dist = Math.abs(clamped - desiredStartMs);
    if (dist < bestDist) {
      bestDist = dist;
      best = clamped;
    }
  }
  return best === null ? null : Math.max(0, Math.round(best));
}

function sourceInfoFor(
  infoById: Record<string, MediaInfo> | undefined,
  sourceId: string,
): MediaInfo | null {
  return infoById?.[sourceId] ?? null;
}

function trackKindCompatibleWithSource(
  track: EditTrack,
  sourceId: string,
  infoById?: Record<string, MediaInfo>,
): string | null {
  const info = sourceInfoFor(infoById, sourceId);
  if (!info) return null;
  if (track.kind === "video" && !info.hasVideo) {
    return i18n.t("editor:validation.audioOnlyOnVideoTrack");
  }
  if (track.kind === "audio" && !info.hasAudio) {
    return i18n.t("editor:validation.noAudioOnAudioTrack");
  }
  return null;
}

export function moveClip(
  project: EditProject,
  clipId: string,
  targetTrackId: string,
  desiredStartMs: number,
  options: { clamp?: boolean; infoById?: Record<string, MediaInfo> } = {},
): EditResult {
  const found = findClip(project, clipId);
  if (!found) return { ok: false, error: i18n.t("editor:validation.clipMissing") };
  const target = findTrack(project, targetTrackId);
  if (!target) return { ok: false, error: i18n.t("editor:validation.targetTrackMissing") };
  const compatError = trackKindCompatibleWithSource(target, found.clip.sourceId, options.infoById);
  if (compatError) return { ok: false, error: compatError };
  const duration = clipDurationMs(found.clip);
  let start = Math.max(0, Math.round(desiredStartMs));
  if (options.clamp) {
    const clamped = clampClipStart(target, clipId, start, duration);
    if (clamped === null) return { ok: false, error: i18n.t("editor:validation.targetTrackNoSpace") };
    start = clamped;
  }
  const next = cloneProject(project);
  const nextTarget = next.tracks.find((t) => t.id === targetTrackId)!;
  const nextSource = next.tracks.find((t) => t.id === found.track.id)!;
  const idx = nextSource.clips.findIndex((c) => c.id === clipId);
  const [clip] = nextSource.clips.splice(idx, 1);
  clip.timelineStartMs = start;
  if (!canPlaceClip(nextTarget, clip, clipId)) {
    return { ok: false, error: i18n.t("editor:validation.overlap") };
  }
  nextTarget.clips.push(clip);
  nextTarget.clips.sort((a, b) => a.timelineStartMs - b.timelineStartMs);
  const limitError = checkProjectLimits(next);
  if (limitError) return { ok: false, error: limitError };
  return { ok: true, project: next };
}

/** Trim the left edge to a new timeline position (clamped to source start, neighbor, min length). */
export function trimClipStart(
  project: EditProject,
  clipId: string,
  desiredTimelineStartMs: number,
): EditResult {
  const found = findClip(project, clipId);
  if (!found) return { ok: false, error: i18n.t("editor:validation.clipMissing") };
  const { track, clip } = found;
  const duration = clipDurationMs(clip);
  const prevEnd = track.clips
    .filter((c) => c.id !== clipId && clipTimelineEndMs(c) <= clip.timelineStartMs)
    .reduce((max, c) => Math.max(max, clipTimelineEndMs(c)), 0);
  const minStart = Math.max(prevEnd, clip.timelineStartMs - clip.sourceStartMs, 0);
  const maxStart = clip.timelineStartMs + duration - MIN_CLIP_MS;
  if (minStart > maxStart) {
    return { ok: false, error: i18n.t("editor:validation.clipTooShortToTrim") };
  }
  const newStart = Math.round(Math.min(Math.max(desiredTimelineStartMs, minStart), maxStart));
  const delta = newStart - clip.timelineStartMs;
  const next = cloneProject(project);
  const nextFound = findClip(next, clipId)!;
  nextFound.clip.timelineStartMs = newStart;
  nextFound.clip.sourceStartMs += delta;
  return { ok: true, project: next };
}

/** Trim the right edge to a new timeline position (clamped to source end, neighbor, min length). */
export function trimClipEnd(
  project: EditProject,
  clipId: string,
  desiredTimelineEndMs: number,
  infoById?: Record<string, MediaInfo>,
): EditResult {
  const found = findClip(project, clipId);
  if (!found) return { ok: false, error: i18n.t("editor:validation.clipMissing") };
  const { track, clip } = found;
  const info = sourceInfoFor(infoById, clip.sourceId);
  const sourceMax = info?.durationMs && info.durationMs > 0 ? info.durationMs : clip.sourceEndMs;
  const maxSourceEnd = Math.max(clip.sourceEndMs, sourceMax);
  const nextStart = track.clips
    .filter((c) => c.id !== clipId && c.timelineStartMs >= clipTimelineEndMs(clip))
    .reduce((min, c) => Math.min(min, c.timelineStartMs), Number.POSITIVE_INFINITY);
  const minEnd = clip.timelineStartMs + MIN_CLIP_MS;
  const maxEnd = Math.min(
    Number.isFinite(nextStart) ? nextStart : Number.POSITIVE_INFINITY,
    clip.timelineStartMs + (maxSourceEnd - clip.sourceStartMs),
  );
  if (maxEnd < minEnd) {
    return { ok: false, error: i18n.t("editor:validation.clipTooShortToTrim") };
  }
  const newEnd = Math.round(Math.min(Math.max(desiredTimelineEndMs, minEnd), maxEnd));
  const next = cloneProject(project);
  const nextFound = findClip(next, clipId)!;
  nextFound.clip.sourceEndMs = clip.sourceStartMs + (newEnd - clip.timelineStartMs);
  return { ok: true, project: next };
}

export function trimClipEdge(
  project: EditProject,
  clipId: string,
  edge: "start" | "end",
  desiredMs: number,
  infoById?: Record<string, MediaInfo>,
): EditResult {
  return edge === "start"
    ? trimClipStart(project, clipId, desiredMs)
    : trimClipEnd(project, clipId, desiredMs, infoById);
}

export function splitClipAt(project: EditProject, clipId: string, atMs: number): EditResult {
  const found = findClip(project, clipId);
  if (!found) return { ok: false, error: i18n.t("editor:validation.clipMissing") };
  const { clip } = found;
  const at = Math.round(atMs);
  const start = clip.timelineStartMs;
  const end = clipTimelineEndMs(clip);
  if (at - start < MIN_CLIP_MS || end - at < MIN_CLIP_MS) {
    return { ok: false, error: i18n.t("editor:validation.playheadInside") };
  }
  const next = cloneProject(project);
  const nextFound = findClip(next, clipId)!;
  const left = nextFound.clip;
  const right: EditClip = {
    ...left,
    id: newId("clip"),
    sourceStartMs: left.sourceStartMs + (at - start),
    timelineStartMs: at,
  };
  left.sourceEndMs = right.sourceStartMs;
  nextFound.track.clips.push(right);
  nextFound.track.clips.sort((a, b) => a.timelineStartMs - b.timelineStartMs);
  const limitError = checkProjectLimits(next);
  if (limitError) return { ok: false, error: limitError };
  return { ok: true, project: next };
}

export function removeClip(project: EditProject, clipId: string): EditResult {
  const found = findClip(project, clipId);
  if (!found) return { ok: false, error: i18n.t("editor:validation.clipMissing") };
  const next = cloneProject(project);
  const track = next.tracks.find((t) => t.id === found.track.id)!;
  track.clips = track.clips.filter((clip) => clip.id !== clipId);
  return { ok: true, project: next };
}

/** Clone a clip onto a brand-new track of the same kind, keeping timing and settings. */
export function duplicateClipToNewTrack(project: EditProject, clipId: string): EditResult {
  const found = findClip(project, clipId);
  if (!found) return { ok: false, error: i18n.t("editor:validation.clipMissing") };
  const kind = found.track.kind;
  const maxTracks = kind === "video" ? MAX_VIDEO_TRACKS : MAX_AUDIO_TRACKS;
  if (countTracks(project, kind) >= maxTracks) {
    return { ok: false, error: maxTracksError(kind, maxTracks) };
  }
  if (projectClipCount(project) >= MAX_CLIPS) {
    return { ok: false, error: i18n.t("editor:validation.maxClips", { max: MAX_CLIPS }) };
  }
  const next = cloneProject(project);
  const trackIndex = next.tracks.findIndex((t) => t.id === found.track.id);
  const newTrack: EditTrack = {
    id: newId(kind === "video" ? "v" : "a"),
    kind,
    muted: false,
    volume: 1,
    clips: [{ ...found.clip, id: newId("clip") }],
  };
  if (kind === "video") {
    // Insert directly above the source video track (video tracks are ordered bottom -> top).
    next.tracks.splice(trackIndex + 1, 0, newTrack);
  } else {
    const lastAudio = next.tracks.map((t) => t.kind).lastIndexOf("audio");
    next.tracks.splice(lastAudio + 1, 0, newTrack);
  }
  const limitError = checkProjectLimits(next);
  if (limitError) return { ok: false, error: limitError };
  return { ok: true, project: next };
}

export interface ClipClipboard {
  clip: EditClip;
}

export function pasteClipAt(
  project: EditProject,
  clipboard: ClipClipboard | null,
  trackId: string,
  timelineStartMs: number,
  infoById?: Record<string, MediaInfo>,
): EditResult {
  if (!clipboard) return { ok: false, error: i18n.t("editor:validation.clipboardEmpty") };
  const target = findTrack(project, trackId);
  if (!target) return { ok: false, error: i18n.t("editor:validation.targetTrackMissing") };
  const compatError = trackKindCompatibleWithSource(target, clipboard.clip.sourceId, infoById);
  if (compatError) return { ok: false, error: compatError };
  const next = cloneProject(project);
  const nextTrack = next.tracks.find((t) => t.id === trackId)!;
  const candidate: EditClip = {
    ...clipboard.clip,
    id: newId("clip"),
    timelineStartMs: Math.max(0, Math.round(timelineStartMs)),
  };
  if (!canPlaceClip(nextTrack, candidate, candidate.id)) {
    return { ok: false, error: i18n.t("editor:validation.playheadOverlap") };
  }
  nextTrack.clips.push(candidate);
  nextTrack.clips.sort((a, b) => a.timelineStartMs - b.timelineStartMs);
  const limitError = checkProjectLimits(next);
  if (limitError) return { ok: false, error: limitError };
  return { ok: true, project: next };
}

export function updateClip(
  project: EditProject,
  clipId: string,
  patch: Partial<Pick<EditClip, "volume" | "muted" | "opacity">>,
): EditProject {
  const next = cloneProject(project);
  const found = findClip(next, clipId);
  if (!found) return next;
  if (patch.volume !== undefined) {
    found.clip.volume = Number.isFinite(patch.volume)
      ? Math.min(MAX_VOLUME, Math.max(MIN_VOLUME, patch.volume))
      : found.clip.volume;
  }
  if (patch.opacity !== undefined) {
    found.clip.opacity = Number.isFinite(patch.opacity)
      ? Math.min(1, Math.max(0, patch.opacity))
      : found.clip.opacity;
  }
  if (patch.muted !== undefined) found.clip.muted = patch.muted;
  return next;
}

export function updateTrack(
  project: EditProject,
  trackId: string,
  patch: Partial<Pick<EditTrack, "volume" | "muted">>,
): EditProject {
  const next = cloneProject(project);
  const track = next.tracks.find((t) => t.id === trackId);
  if (!track) return next;
  if (patch.volume !== undefined) {
    track.volume = Number.isFinite(patch.volume)
      ? Math.min(MAX_VOLUME, Math.max(MIN_VOLUME, patch.volume))
      : track.volume;
  }
  if (patch.muted !== undefined) track.muted = patch.muted;
  return next;
}

export function updateProjectSettings(
  project: EditProject,
  patch: Partial<Pick<EditProject, "name" | "width" | "height" | "fps">>,
): EditProject {
  const next = cloneProject(project);
  if (patch.name !== undefined) next.name = patch.name;
  if (patch.width !== undefined && Number.isFinite(patch.width)) {
    next.width = Math.min(7680, Math.max(16, Math.floor(patch.width / 2) * 2));
  }
  if (patch.height !== undefined && Number.isFinite(patch.height)) {
    next.height = Math.min(7680, Math.max(16, Math.floor(patch.height / 2) * 2));
  }
  if (patch.fps !== undefined && Number.isFinite(patch.fps)) {
    next.fps = Math.min(120, Math.max(1, Math.round(patch.fps)));
  }
  return next;
}

export function activeClipsAt(
  project: EditProject,
  timeMs: number,
): Array<{ track: EditTrack; clip: EditClip; trackIndex: number; isVideo: boolean }> {
  const active: Array<{ track: EditTrack; clip: EditClip; trackIndex: number; isVideo: boolean }> = [];
  for (let ti = 0; ti < project.tracks.length; ti += 1) {
    const track = project.tracks[ti];
    for (const clip of track.clips) {
      if (timeMs >= clip.timelineStartMs && timeMs < clipTimelineEndMs(clip)) {
        active.push({ track, clip, trackIndex: ti, isVideo: track.kind === "video" });
      }
    }
  }
  return active;
}

export function snapToCandidates(timeMs: number, candidates: number[], thresholdMs: number): number {
  let best = timeMs;
  let bestDist = thresholdMs;
  for (const candidate of candidates) {
    if (!Number.isFinite(candidate)) continue;
    const dist = Math.abs(candidate - timeMs);
    if (dist <= bestDist) {
      bestDist = dist;
      best = candidate;
    }
  }
  return Math.round(best);
}

/** Nearest edge candidates (0, playhead, clip boundaries) used while dragging/trimming. */
export function snapCandidates(
  project: EditProject,
  options: { excludeClipId?: string; includePlayheadMs?: number | null } = {},
): number[] {
  const out = [0];
  for (const track of project.tracks) {
    for (const clip of track.clips) {
      if (clip.id === options.excludeClipId) continue;
      out.push(clip.timelineStartMs, clipTimelineEndMs(clip));
    }
  }
  if (typeof options.includePlayheadMs === "number" && Number.isFinite(options.includePlayheadMs)) {
    out.push(options.includePlayheadMs);
  }
  return out;
}

/**
 * Frontend mirror of the backend replace-eligibility rule: a single clip at timeline 0 on a
 * matching track kind. For audio output the source must be audio-only.
 */
export function canReplaceOriginal(
  project: EditProject,
  outputKind: OutputKind,
  infoById: Record<string, MediaInfo>,
): boolean {
  const clips: Array<{ track: EditTrack; clip: EditClip }> = [];
  for (const track of project.tracks) {
    for (const clip of track.clips) clips.push({ track, clip });
  }
  if (clips.length !== 1) return false;
  const { track, clip } = clips[0];
  if (clip.timelineStartMs !== 0) return false;
  const info = infoById[clip.sourceId];
  if (!info) return false;
  if (outputKind === "video") return track.kind === "video" && info.hasVideo;
  return track.kind === "audio" && info.hasAudio && !info.hasVideo;
}

export function sourceInfoRecord(
  sources: Iterable<[string, MediaInfo]>,
): Record<string, MediaInfo> {
  const out: Record<string, MediaInfo> = {};
  for (const [id, info] of sources) out[id] = info;
  return out;
}

export function formatEditorTime(ms: number, withMillis = true): string {
  if (!Number.isFinite(ms) || ms < 0) ms = 0;
  const total = Math.round(ms);
  const h = Math.floor(total / 3_600_000);
  const m = Math.floor((total % 3_600_000) / 60_000);
  const s = Math.floor((total % 60_000) / 1000);
  const millis = total % 1000;
  const base = h > 0
    ? `${h}:${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`
    : `${String(m).padStart(2, "0")}:${String(s).padStart(2, "0")}`;
  return withMillis ? `${base}.${String(millis).padStart(3, "0")}` : base;
}

export function parseEditorTime(input: string): number | null {
  const trimmed = input.trim();
  if (!trimmed) return null;
  const parts = trimmed.split(":");
  if (parts.length > 3 || parts.some((p) => p === "" || !/^\d+(\.\d+)?$/.test(p))) return null;
  const nums = parts.map(Number);
  let seconds = 0;
  for (const n of nums) seconds = seconds * 60 + n;
  if (!Number.isFinite(seconds) || seconds < 0) return null;
  return Math.round(seconds * 1000);
}
