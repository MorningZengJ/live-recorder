import { beforeAll, describe, expect, it } from "vitest";
import i18n from "../i18n";
import type { EditClip, EditProject, EditTrack, MediaInfo, Recording, TrackKind } from "./types";
import {
  MAX_CLIPS,
  addClipFromSource,
  addTrack,
  canReplaceOriginal,
  clampClipStart,
  duplicateClipToNewTrack,
  findClip,
  formatEditorTime,
  newEmptyProject,
  parseEditorTime,
  pasteClipAt,
  pickDefaultTrack,
  projectDurationMs,
  removeClip,
  removeTrack,
  snapToCandidates,
  splitClipAt,
  trackLabel,
  trimClipEnd,
  trimClipStart,
  updateClip,
  updateTrack,
  moveClip,
} from "./editor";

beforeAll(async () => {
  await i18n.changeLanguage("zh-CN");
});

function makeInfo(id: string, overrides: Partial<MediaInfo> = {}): MediaInfo {
  return {
    id,
    durationMs: 10_000,
    hasVideo: true,
    hasAudio: true,
    width: 1920,
    height: 1080,
    fps: 30,
    ...overrides,
  };
}

function makeRecording(id: string, overrides: Partial<Recording> = {}): Recording {
  return {
    id,
    title: `素材 ${id}`,
    author: "主播A",
    sourceUrl: "https://example.invalid/live",
    pluginId: "demo",
    pluginName: "Demo Live",
    pluginVersion: "1.0.0",
    qualityLabel: "1080P",
    outputPath: `C:/tmp/${id}.mp4`,
    container: "mp4",
    durationMs: 10_000,
    sizeBytes: 1_000_000,
    startedAt: "2026-01-01T00:00:00.000Z",
    endedAt: "2026-01-01T00:00:10.000Z",
    status: "completed",
    thumbnailPath: null,
    error: null,
    createdAt: "2026-01-01T00:00:10.000Z",
    ...overrides,
  };
}

function track(id: string, kind: TrackKind, clips: EditClip[] = []): EditTrack {
  return { id, kind, muted: false, volume: 1, clips };
}

function clip(
  id: string,
  sourceId: string,
  sourceStartMs: number,
  sourceEndMs: number,
  timelineStartMs: number,
): EditClip {
  return {
    id,
    sourceId,
    sourceStartMs,
    sourceEndMs,
    timelineStartMs,
    volume: 1,
    muted: false,
    opacity: 1,
  };
}

function project(tracks: EditTrack[]): EditProject {
  return { name: "测试", width: 1920, height: 1080, fps: 30, tracks };
}

const infos: Record<string, MediaInfo> = {
  a: makeInfo("a"),
  b: makeInfo("b", { durationMs: 8_000 }),
  audio: makeInfo("audio", { hasVideo: false, durationMs: 12_000 }),
  silent: makeInfo("silent", { hasAudio: false, durationMs: 5_000 }),
};

describe("adding sources and tracks", () => {
  it("appends video clips to V1 and audio-only clips to A1", () => {
    let p = newEmptyProject();
    const v1 = p.tracks[0].id;
    const a1 = p.tracks[1].id;
    const r1 = addClipFromSource(p, { recording: makeRecording("a"), info: infos.a });
    expect(r1.ok).toBe(true);
    if (!r1.ok) return;
    p = r1.project;
    const r2 = addClipFromSource(p, { recording: makeRecording("b"), info: infos.b });
    expect(r2.ok).toBe(true);
    if (!r2.ok) return;
    p = r2.project;
    expect(p.tracks[0].clips.map((c) => c.timelineStartMs)).toEqual([0, 10_000]);
    expect(p.tracks[0].clips[1].sourceEndMs).toBe(8_000);

    const r3 = addClipFromSource(p, { recording: makeRecording("audio", { container: "m4a" }), info: infos.audio });
    expect(r3.ok).toBe(true);
    if (!r3.ok) return;
    p = r3.project;
    expect(p.tracks[0].id).toBe(v1);
    expect(p.tracks[1].id).toBe(a1);
    expect(p.tracks[1].clips).toHaveLength(1);
    expect(p.tracks[1].clips[0].sourceId).toBe("audio");
    expect(projectDurationMs(p)).toBe(18_000);
  });

  it("prefers the selected compatible track and falls back for audio-only sources", () => {
    const p = project([track("v1", "video"), track("v2", "video"), track("a1", "audio")]);
    expect(pickDefaultTrack(p, infos.a, "v2")?.id).toBe("v2");
    // Audio-only cannot go on a video track; falls back to the first audio track.
    expect(pickDefaultTrack(p, infos.audio, "v2")?.id).toBe("a1");
    // A video source can be placed on an audio track when it has audio.
    expect(pickDefaultTrack(p, infos.a, "a1")?.id).toBe("a1");
    // A silent video cannot go on an audio track; falls back to the first video track.
    expect(pickDefaultTrack(p, infos.silent, "a1")?.id).toBe("v1");
  });

  it("rejects overlapping explicit positions and project limits", () => {
    const p = project([track("v1", "video", [clip("c1", "a", 0, 5000, 0)])]);
    const overlap = addClipFromSource(
      p,
      { recording: makeRecording("b"), info: infos.b },
      { trackId: "v1", timelineStartMs: 2000 },
    );
    expect(overlap.ok).toBe(false);

    const ok = addClipFromSource(
      p,
      { recording: makeRecording("b"), info: infos.b },
      { trackId: "v1", timelineStartMs: 5000 },
    );
    expect(ok.ok).toBe(true);

    let full = project([
      track(
        "v1",
        "video",
        Array.from({ length: MAX_CLIPS }, (_, i) => clip(`c${i}`, "a", 0, 100, i * 100)),
      ),
    ]);
    const tooMany = addClipFromSource(full, { recording: makeRecording("b"), info: infos.b });
    expect(tooMany.ok).toBe(false);
    full = project([track("v1", "video")]);
    expect(addTrack(full, "video").ok).toBe(true);
  });

  it("adds video tracks on top of the video stack and audio tracks at the end", () => {
    let p = project([track("v1", "video"), track("a1", "audio")]);
    const r1 = addTrack(p, "video");
    expect(r1.ok).toBe(true);
    if (!r1.ok) return;
    p = r1.project;
    expect(p.tracks.map((t) => t.kind)).toEqual(["video", "video", "audio"]);
    const r2 = addTrack(p, "audio");
    expect(r2.ok).toBe(true);
    if (!r2.ok) return;
    p = r2.project;
    expect(p.tracks.map((t) => t.kind)).toEqual(["video", "video", "audio", "audio"]);
    expect(trackLabel(p, p.tracks[0].id)).toBe("V1");
    expect(trackLabel(p, p.tracks[1].id)).toBe("V2");
    expect(trackLabel(p, p.tracks[2].id)).toBe("A1");
    expect(trackLabel(p, p.tracks[3].id)).toBe("A2");

    const removed = removeTrack(p, p.tracks[1].id);
    expect(removed.ok).toBe(true);
    if (removed.ok) expect(removed.project.tracks).toHaveLength(3);
  });
});

describe("moving, trimming and splitting clips", () => {
  it("moves clips across tracks and rejects collisions or incompatible tracks", () => {
    const p = project([
      track("v1", "video", [clip("c1", "a", 0, 4000, 0), clip("c2", "b", 0, 3000, 5000)]),
      track("v2", "video"),
      track("a1", "audio"),
    ]);
    const moved = moveClip(p, "c1", "v2", 1000, { infoById: infos });
    expect(moved.ok).toBe(true);
    if (moved.ok) {
      expect(findClip(moved.project, "c1")!.track.id).toBe("v2");
      expect(findClip(moved.project, "c1")!.clip.timelineStartMs).toBe(1000);
    }
    const collision = moveClip(p, "c1", "v1", 4000, { infoById: infos });
    expect(collision.ok).toBe(false);

    const clamped = moveClip(p, "c1", "v1", 4000, { clamp: true, infoById: infos });
    expect(clamped.ok).toBe(true);
    // Gaps for c1 (4000ms) are [0, 1000] and [8000, ...]; 1000 is nearest to 4000.
    if (clamped.ok) expect(findClip(clamped.project, "c1")!.clip.timelineStartMs).toBe(1000);

    // A video clip with audio can move to an audio track, but an audio-only clip cannot move to video.
    expect(moveClip(p, "c1", "a1", 0, { infoById: infos }).ok).toBe(true);
    const audioOnly = project([
      track("v1", "video"),
      track("a1", "audio", [clip("ca", "audio", 0, 2000, 0)]),
    ]);
    const bad = moveClip(audioOnly, "ca", "v1", 0, { infoById: infos });
    expect(bad.ok).toBe(false);
    expect(bad.ok ? "" : bad.error).toContain("纯音频");
  });

  it("clamps a move into the nearest gap", () => {
    const t = track("v1", "video", [
      clip("c1", "a", 0, 3000, 0),
      clip("c2", "a", 0, 3000, 4000),
    ]);
    expect(clampClipStart(t, "c2", 1000, 3000)).toBe(3000);
    expect(clampClipStart(t, "c2", 2000, 3000)).toBe(3000);
    // c1 occupies [0, 3000], so the earliest free position for c2 is 3000.
    expect(clampClipStart(t, "c2", 0, 3000)).toBe(3000);
    expect(clampClipStart(t, "c2", 9000, 3000)).toBe(9000);
    // A 6000ms clip does not fit before c2 (ends at 4000), so it clamps to the tail gap.
    expect(clampClipStart(t, "c1", 3000, 6000)).toBe(7000);
  });

  it("trims the left edge within source bounds, neighbors and minimum length", () => {
    const p = project([track("v1", "video", [clip("c1", "a", 2000, 6000, 3000)])]);
    // Extend left by 1s: sourceStart 1000, timelineStart 2000.
    const extended = trimClipStart(p, "c1", 2000);
    expect(extended.ok).toBe(true);
    if (extended.ok) {
      const c = findClip(extended.project, "c1")!.clip;
      expect(c.timelineStartMs).toBe(2000);
      expect(c.sourceStartMs).toBe(1000);
    }
    // Cannot extend before source 0 (timeline would be 1000 at minimum).
    const clamped = trimClipStart(p, "c1", 0);
    expect(clamped.ok).toBe(true);
    if (clamped.ok) {
      expect(findClip(clamped.project, "c1")!.clip.timelineStartMs).toBe(1000);
      expect(findClip(clamped.project, "c1")!.clip.sourceStartMs).toBe(0);
    }
    // Cannot shorten below 100ms.
    const shortened = trimClipStart(p, "c1", 10_000);
    expect(shortened.ok).toBe(true);
    if (shortened.ok) {
      const c = findClip(shortened.project, "c1")!.clip;
      expect(c.sourceEndMs - c.sourceStartMs).toBe(100);
    }
  });

  it("trims the right edge within source duration, neighbors and minimum length", () => {
    const p = project([
      track("v1", "video", [clip("c1", "b", 0, 3000, 0), clip("c2", "b", 0, 2000, 5000)]),
    ]);
    const extended = trimClipEnd(p, "c1", 4500, infos);
    expect(extended.ok).toBe(true);
    if (extended.ok) expect(findClip(extended.project, "c1")!.clip.sourceEndMs).toBe(4500);
    // Neighbor at 5000 blocks extension.
    const blockedByNeighbor = trimClipEnd(p, "c1", 8000, infos);
    expect(blockedByNeighbor.ok).toBe(true);
    if (blockedByNeighbor.ok) expect(findClip(blockedByNeighbor.project, "c1")!.clip.sourceEndMs).toBe(5000);
    // Source b is only 8000ms long, so a clip starting at 0 cannot exceed 8000 even without neighbor.
    const single = project([track("v1", "video", [clip("c1", "b", 0, 3000, 0)])]);
    const limitedBySource = trimClipEnd(single, "c1", 20_000, infos);
    expect(limitedBySource.ok).toBe(true);
    if (limitedBySource.ok) expect(findClip(limitedBySource.project, "c1")!.clip.sourceEndMs).toBe(8000);
    // Minimum length.
    const min = trimClipEnd(single, "c1", 0, infos);
    expect(min.ok).toBe(true);
    if (min.ok) {
      const c = findClip(min.project, "c1")!.clip;
      expect(c.sourceEndMs - c.sourceStartMs).toBe(100);
    }
  });

  it("splits at the playhead and preserves source ranges", () => {
    const p = project([track("v1", "video", [clip("c1", "a", 1000, 5000, 2000)])]);
    const split = splitClipAt(p, "c1", 3500);
    expect(split.ok).toBe(true);
    if (!split.ok) return;
    const clips = split.project.tracks[0].clips;
    expect(clips).toHaveLength(2);
    expect(clips[0].sourceStartMs).toBe(1000);
    expect(clips[0].sourceEndMs).toBe(2500);
    expect(clips[0].timelineStartMs).toBe(2000);
    expect(clips[1].sourceStartMs).toBe(2500);
    expect(clips[1].sourceEndMs).toBe(5000);
    expect(clips[1].timelineStartMs).toBe(3500);
    expect(clips[1].id).not.toBe(clips[0].id);

    expect(splitClipAt(p, "c1", 2000).ok).toBe(false);
    expect(splitClipAt(p, "c1", 5950).ok).toBe(false);
    expect(splitClipAt(p, "c1", 9000).ok).toBe(false);
  });

  it("removes clips", () => {
    const p = project([track("v1", "video", [clip("c1", "a", 0, 2000, 0)])]);
    const removed = removeClip(p, "c1");
    expect(removed.ok).toBe(true);
    if (removed.ok) expect(removed.project.tracks[0].clips).toHaveLength(0);
    expect(removeClip(p, "missing").ok).toBe(false);
  });
});

describe("copying clips to new tracks and pasting", () => {
  it("duplicates a video clip onto a new track directly above the source", () => {
    const p = project([
      track("v1", "video", [clip("c1", "a", 1000, 3000, 500)]),
      track("v2", "video"),
      track("a1", "audio"),
    ]);
    const dup = duplicateClipToNewTrack(p, "c1");
    expect(dup.ok).toBe(true);
    if (!dup.ok) return;
    expect(dup.project.tracks.map((t) => t.kind)).toEqual(["video", "video", "video", "audio"]);
    // New track is directly above V1, below the old V2.
    const newTrack = dup.project.tracks[1];
    expect(newTrack.id).not.toBe("v2");
    expect(newTrack.clips).toHaveLength(1);
    const copy = newTrack.clips[0];
    expect(copy.id).not.toBe("c1");
    expect(copy.sourceId).toBe("a");
    expect(copy.timelineStartMs).toBe(500);
    expect(copy.sourceStartMs).toBe(1000);
    expect(copy.sourceEndMs).toBe(3000);
    // Original is untouched.
    expect(dup.project.tracks[0].clips[0].id).toBe("c1");
  });

  it("duplicates an audio clip onto a new audio track at the end", () => {
    const p = project([
      track("v1", "video"),
      track("a1", "audio", [clip("ca", "audio", 0, 2000, 0)]),
      track("a2", "audio"),
    ]);
    const dup = duplicateClipToNewTrack(p, "ca");
    expect(dup.ok).toBe(true);
    if (!dup.ok) return;
    expect(dup.project.tracks.map((t) => t.kind)).toEqual(["video", "audio", "audio", "audio"]);
    expect(dup.project.tracks[3].clips[0].sourceId).toBe("audio");
  });

  it("pastes a clip at the playhead when the position is free", () => {
    const p = project([
      track("v1", "video", [clip("c1", "a", 0, 2000, 0)]),
      track("v2", "video"),
    ]);
    const clipboard = { clip: findClip(p, "c1")!.clip };
    const pasted = pasteClipAt(p, clipboard, "v2", 1500, infos);
    expect(pasted.ok).toBe(true);
    if (pasted.ok) {
      const clips = pasted.project.tracks[1].clips;
      expect(clips).toHaveLength(1);
      expect(clips[0].timelineStartMs).toBe(1500);
      expect(clips[0].id).not.toBe("c1");
    }
    // Collision on V1 at the playhead.
    expect(pasteClipAt(p, clipboard, "v1", 1000, infos).ok).toBe(false);
    // Audio-only clip cannot be pasted onto a video track.
    const audioClip = { clip: clip("ca", "audio", 0, 1000, 0) };
    const bad = pasteClipAt(p, audioClip, "v1", 5000, infos);
    expect(bad.ok).toBe(false);
    expect(pasteClipAt(p, null, "v2", 0, infos).ok).toBe(false);
  });
});

describe("clip/track properties and replace eligibility", () => {
  it("clamps volume and opacity updates", () => {
    const p = project([track("v1", "video", [clip("c1", "a", 0, 2000, 0)])]);
    const updated = updateClip(p, "c1", { volume: 9, opacity: -1, muted: true });
    const c = updated.tracks[0].clips[0];
    expect(c.volume).toBe(2);
    expect(c.opacity).toBe(0);
    expect(c.muted).toBe(true);
    const updatedTrack = updateTrack(updated, "v1", { volume: 0.5, muted: true });
    expect(updatedTrack.tracks[0].volume).toBe(0.5);
    expect(updatedTrack.tracks[0].muted).toBe(true);
  });

  it("allows replace only for a single clip at zero on a matching track", () => {
    const singleVideo = project([track("v1", "video", [clip("c1", "a", 1000, 4000, 0)])]);
    expect(canReplaceOriginal(singleVideo, "video", infos)).toBe(true);
    expect(canReplaceOriginal(singleVideo, "audio", infos)).toBe(false);

    const shifted = project([track("v1", "video", [clip("c1", "a", 0, 4000, 200)])]);
    expect(canReplaceOriginal(shifted, "video", infos)).toBe(false);

    const two = project([
      track("v1", "video", [clip("c1", "a", 0, 2000, 0), clip("c2", "a", 2000, 4000, 2000)]),
    ]);
    expect(canReplaceOriginal(two, "video", infos)).toBe(false);

    const singleAudio = project([track("a1", "audio", [clip("c1", "audio", 0, 2000, 0)])]);
    expect(canReplaceOriginal(singleAudio, "audio", infos)).toBe(true);
    expect(canReplaceOriginal(singleAudio, "video", infos)).toBe(false);

    const audioFromVideo = project([track("v1", "video", [clip("c1", "a", 0, 2000, 0)])]);
    expect(canReplaceOriginal(audioFromVideo, "audio", infos)).toBe(false);
  });
});

describe("time helpers", () => {
  it("snaps to the nearest candidate within threshold", () => {
    expect(snapToCandidates(1040, [0, 1000, 5000], 80)).toBe(1000);
    expect(snapToCandidates(1100, [0, 1000, 5000], 80)).toBe(1100);
    expect(snapToCandidates(4970, [0, 1000, 5000], 80)).toBe(5000);
  });

  it("formats and parses editor timecodes", () => {
    expect(formatEditorTime(0)).toBe("00:00.000");
    expect(formatEditorTime(65_432)).toBe("01:05.432");
    expect(formatEditorTime(3_665_001)).toBe("1:01:05.001");
    expect(parseEditorTime("01:05.5")).toBe(65_500);
    expect(parseEditorTime("1:01:05.001")).toBe(3_665_001);
    expect(parseEditorTime("bad")).toBeNull();
    expect(parseEditorTime("1:2:3:4")).toBeNull();
  });
});
