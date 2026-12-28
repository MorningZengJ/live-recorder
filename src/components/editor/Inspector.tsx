import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  AudioLines,
  Copy,
  CopyPlus,
  Film,
  Layers,
  Scissors,
  Trash2,
  Volume2,
  VolumeX,
  type LucideIcon,
} from "lucide-react";
import type { EditClip, EditProject, EditTrack, MediaInfo, Recording, TrackKind } from "../../lib/types";
import {
  MAX_VOLUME,
  clipDurationMs,
  clipTimelineEndMs,
  findClip,
  findTrack,
  formatEditorTime,
  parseEditorTime,
  trackLabel,
} from "../../lib/editor";
import { Badge, Button } from "../ui";
import { cx } from "../../lib/format";

interface InspectorProps {
  project: EditProject;
  infoById: Record<string, MediaInfo>;
  recordingsById: Record<string, Recording>;
  selectedClipId: string | null;
  selectedTrackId: string | null;
  timeMs: number;
  onUpdateClip: (clipId: string, patch: Partial<Pick<EditClip, "volume" | "muted" | "opacity">>) => void;
  onTrimClip: (clipId: string, edge: "start" | "end", valueMs: number) => void;
  onSplit: (clipId: string) => void;
  onCopy: (clipId: string) => void;
  onDuplicateToNewTrack: (clipId: string) => void;
  onDelete: (clipId: string) => void;
  onUpdateTrack: (trackId: string, patch: Partial<Pick<EditTrack, "volume" | "muted">>) => void;
  onRemoveTrack: (trackId: string) => void;
  onAddTrack: (kind: TrackKind) => void;
  onUpdateProject: (patch: Partial<Pick<EditProject, "name" | "width" | "height" | "fps">>) => void;
}

function Section({ title, icon: Icon, children }: { title: string; icon: LucideIcon; children: React.ReactNode }) {
  return (
    <section className="rounded-xl border border-white/[0.06] bg-white/[0.02] p-3">
      <div className="mb-2.5 flex items-center gap-1.5 text-[11px] font-medium uppercase tracking-wider text-muted">
        <Icon size={11} />
        {title}
      </div>
      {children}
    </section>
  );
}

/** Numeric slider that reports the final value once the pointer/key interaction ends. */
function SliderField({
  label,
  value,
  min,
  max,
  step,
  suffix,
  onCommit,
}: {
  label: string;
  value: number;
  min: number;
  max: number;
  step: number;
  suffix: string;
  onCommit: (value: number) => void;
}) {
  const [draft, setDraft] = useState(value);
  const draftRef = useRef(draft);
  draftRef.current = draft;
  const dirtyRef = useRef(false);

  useEffect(() => {
    if (!dirtyRef.current) setDraft(value);
  }, [value]);

  const commit = () => {
    if (!dirtyRef.current) return;
    dirtyRef.current = false;
    if (Math.abs(draftRef.current - value) > 1e-4) onCommit(draftRef.current);
  };

  return (
    <div>
      <div className="mb-1 flex items-center justify-between text-[11.5px] text-muted">
        <span>{label}</span>
        <span className="font-mono text-paper/75">{Math.round(draft * 100)}%</span>
      </div>
      <input
        type="range"
        min={min}
        max={max}
        step={step}
        value={draft}
        aria-label={label}
        onChange={(event) => {
          dirtyRef.current = true;
          setDraft(Number(event.target.value));
        }}
        onPointerUp={commit}
        onKeyUp={commit}
        onBlur={commit}
        className="h-1 w-full cursor-pointer accent-[var(--color-rec-500)]"
      />
      <div className="sr-only">{suffix}</div>
    </div>
  );
}

/** Text time field that commits a parsed value on Enter/blur. */
function TimeField({
  label,
  valueMs,
  hint,
  onCommit,
}: {
  label: string;
  valueMs: number;
  hint?: string;
  onCommit: (ms: number) => void;
}) {
  const [text, setText] = useState(() => formatEditorTime(valueMs));
  const focusedRef = useRef(false);

  useEffect(() => {
    if (!focusedRef.current) setText(formatEditorTime(valueMs));
  }, [valueMs]);

  const submit = () => {
    const parsed = parseEditorTime(text);
    if (parsed === null) {
      setText(formatEditorTime(valueMs));
      return;
    }
    onCommit(parsed);
  };

  return (
    <label className="block min-w-0">
      <span className="mb-1 block text-[11px] text-muted">{label}</span>
      <input
        value={text}
        spellCheck={false}
        onFocus={() => {
          focusedRef.current = true;
        }}
        onChange={(event) => setText(event.target.value)}
        onBlur={() => {
          focusedRef.current = false;
          submit();
          setText(formatEditorTime(valueMs));
        }}
        onKeyDown={(event) => {
          if (event.key === "Enter") {
            event.preventDefault();
            submit();
            event.currentTarget.blur();
          }
        }}
        className="input-base h-8 px-2 font-mono text-[11.5px]"
      />
      {hint && <span className="mt-1 block font-mono text-[9.5px] text-muted/70">{hint}</span>}
    </label>
  );
}

/** Integer field used for canvas width/height/fps. */
function NumberField({
  label,
  value,
  min,
  max,
  onCommit,
}: {
  label: string;
  value: number;
  min: number;
  max: number;
  onCommit: (value: number) => void;
}) {
  const [text, setText] = useState(String(value));
  const focusedRef = useRef(false);

  useEffect(() => {
    if (!focusedRef.current) setText(String(value));
  }, [value]);

  const submit = () => {
    const parsed = Math.round(Number(text));
    if (!Number.isFinite(parsed) || parsed < min || parsed > max) {
      setText(String(value));
      return;
    }
    if (parsed !== value) onCommit(parsed);
  };

  return (
    <label className="block min-w-0">
      <span className="mb-1 block text-[11px] text-muted">{label}</span>
      <input
        type="number"
        min={min}
        max={max}
        value={text}
        onFocus={() => {
          focusedRef.current = true;
        }}
        onChange={(event) => setText(event.target.value)}
        onBlur={() => {
          focusedRef.current = false;
          submit();
          setText(String(value));
        }}
        onKeyDown={(event) => {
          if (event.key === "Enter") {
            event.preventDefault();
            submit();
            event.currentTarget.blur();
          }
        }}
        className="input-base h-8 px-2 font-mono text-[11.5px]"
      />
    </label>
  );
}

export function Inspector({
  project,
  infoById,
  recordingsById,
  selectedClipId,
  selectedTrackId,
  timeMs,
  onUpdateClip,
  onTrimClip,
  onSplit,
  onCopy,
  onDuplicateToNewTrack,
  onDelete,
  onUpdateTrack,
  onRemoveTrack,
  onAddTrack,
  onUpdateProject,
}: InspectorProps) {
  const { t } = useTranslation(["editor", "common"]);
  const found = selectedClipId ? findClip(project, selectedClipId) : null;
  const track = found?.track ?? (selectedTrackId ? findTrack(project, selectedTrackId) : null);

  if (found) {
    const { clip } = found;
    const recording = recordingsById[clip.sourceId];
    const info = infoById[clip.sourceId];
    const title = recording?.title ?? t("media.fallbackTitle");
    const isVideo = found.track.kind === "video";
    const start = clip.timelineStartMs;
    const end = clipTimelineEndMs(clip);
    const inside = timeMs > start && timeMs < end;
    const sourceMax = info?.durationMs && info.durationMs > 0 ? info.durationMs : clip.sourceEndMs;
    const canExtendEnd = clip.sourceEndMs < sourceMax;

    return (
      <aside className="panel flex h-full min-h-0 flex-col overflow-hidden">
        <div className="border-b border-white/[0.06] px-3 py-2.5">
          <div className="text-[12px] font-semibold text-paper">{t("inspector.title")}</div>
          <div className="mt-0.5 truncate text-[10.5px] text-muted" title={title}>
            {title}
          </div>
        </div>
        <div className="thin-scroll min-h-0 flex-1 space-y-2.5 overflow-y-auto p-2.5">
          <div className="flex items-center gap-2 rounded-xl border border-white/[0.06] bg-white/[0.02] px-3 py-2.5">
            <span
              className={cx(
                "grid h-8 w-8 shrink-0 place-items-center rounded-lg border",
                isVideo
                  ? "border-rec-500/25 bg-rec-500/10 text-rec-400"
                  : "border-ok-500/25 bg-ok-500/10 text-ok-400",
              )}
            >
              {isVideo ? <Film size={14} /> : <AudioLines size={14} />}
            </span>
            <div className="min-w-0 flex-1">
              <div className="text-[11.5px] font-medium text-paper/85">{title}</div>
              <div className="mt-0.5 flex items-center gap-1.5 text-[10px] text-muted">
                <span>{isVideo ? t("inspector.videoClip") : t("inspector.audioClip")}</span>
                <span className="text-muted/40">·</span>
                <span>{trackLabel(project, found.track.id)}</span>
                <span className="text-muted/40">·</span>
                <span className="font-mono">{formatEditorTime(clipDurationMs(clip))}</span>
              </div>
            </div>
            {clip.muted && <Badge tone="warn">{t("inspector.muted")}</Badge>}
          </div>

          <Section title={t("inspector.timelinePosition")} icon={Scissors}>
            <div className="grid grid-cols-2 gap-2">
              <TimeField
                label={t("inspector.start")}
                valueMs={start}
                onCommit={(ms) => onTrimClip(clip.id, "start", ms)}
              />
              <TimeField
                label={t("inspector.end")}
                valueMs={end}
                onCommit={(ms) => onTrimClip(clip.id, "end", ms)}
              />
            </div>
            <div className="mt-2 space-y-0.5 font-mono text-[10px] text-muted/80">
              <div>
                {t("inspector.sourceRange", {
                  start: formatEditorTime(clip.sourceStartMs),
                  end: formatEditorTime(clip.sourceEndMs),
                })}
              </div>
              <div>{t("inspector.clipDuration", { duration: formatEditorTime(clipDurationMs(clip)) })}</div>
              {!canExtendEnd && <div className="text-muted/60">{t("inspector.sourceEndReached")}</div>}
            </div>
          </Section>

          <Section title={t("inspector.audioSection")} icon={Volume2}>
            <SliderField
              label={t("inspector.volume")}
              value={clip.volume}
              min={0}
              max={MAX_VOLUME}
              step={0.01}
              suffix="0–200%"
              onCommit={(volume) => onUpdateClip(clip.id, { volume })}
            />
            <button
              type="button"
              onClick={() => onUpdateClip(clip.id, { muted: !clip.muted })}
              className={cx(
                "mt-2 inline-flex w-full items-center justify-center gap-1.5 rounded-lg border px-2 py-1.5 text-[11.5px] transition-colors",
                clip.muted
                  ? "border-warn-400/35 bg-warn-400/10 text-warn-400"
                  : "border-white/[0.08] bg-white/[0.03] text-paper/70 hover:bg-white/[0.06]",
              )}
            >
              {clip.muted ? <VolumeX size={12} /> : <Volume2 size={12} />}
              {clip.muted ? t("inspector.unmuteClip") : t("inspector.muteClip")}
            </button>
          </Section>

          {isVideo && (
            <Section title={t("inspector.videoSection")} icon={Layers}>
              <SliderField
                label={t("inspector.opacity")}
                value={clip.opacity}
                min={0}
                max={1}
                step={0.01}
                suffix="0–100%"
                onCommit={(opacity) => onUpdateClip(clip.id, { opacity })}
              />
              <div className="mt-1.5 text-[10px] leading-relaxed text-muted/75">
                {t("inspector.opacityHint")}
              </div>
            </Section>
          )}

          <Section title={t("inspector.clipActions")} icon={Copy}>
            <div className="grid grid-cols-2 gap-1.5">
              <Button
                variant="secondary"
                size="sm"
                disabled={!inside}
                icon={<Scissors size={12} />}
                onClick={() => onSplit(clip.id)}
              >
                {t("inspector.split")}
              </Button>
              <Button variant="secondary" size="sm" icon={<Copy size={12} />} onClick={() => onCopy(clip.id)}>
                {t("inspector.copy")}
              </Button>
              <Button
                variant="secondary"
                size="sm"
                icon={<CopyPlus size={12} />}
                onClick={() => onDuplicateToNewTrack(clip.id)}
              >
                {t("inspector.newTrack")}
              </Button>
              <Button
                variant="outline-danger"
                size="sm"
                icon={<Trash2 size={12} />}
                onClick={() => onDelete(clip.id)}
              >
                {t("common:actions.delete")}
              </Button>
            </div>
            {!inside && (
              <div className="mt-1.5 text-[10px] text-muted/70">{t("inspector.splitNeedsPlayhead")}</div>
            )}
          </Section>
        </div>
      </aside>
    );
  }

  return (
    <aside className="panel flex min-h-0 flex-col overflow-hidden">
      <div className="border-b border-white/[0.06] px-3 py-2.5">
        <div className="text-[12px] font-semibold text-paper">{t("inspector.title")}</div>
        <div className="mt-0.5 text-[10.5px] text-muted">{t("inspector.noSelection")}</div>
      </div>
      <div className="thin-scroll min-h-0 flex-1 space-y-2.5 overflow-y-auto p-2.5">
        {track ? (
          <Section title={t("inspector.trackSection", { track: trackLabel(project, track.id) })} icon={Layers}>
            <div className="mb-2 flex items-center justify-between text-[11.5px] text-paper/75">
              <span>{track.kind === "video" ? t("inspector.videoTrack") : t("inspector.audioTrack")}</span>
              <span className="font-mono text-[10px] text-muted">
                {t("inspector.clipCount", { count: track.clips.length })}
              </span>
            </div>
            <SliderField
              label={t("inspector.trackVolume")}
              value={track.volume}
              min={0}
              max={MAX_VOLUME}
              step={0.01}
              suffix="0–200%"
              onCommit={(volume) => onUpdateTrack(track.id, { volume })}
            />
            <div className="mt-2 grid grid-cols-2 gap-1.5">
              <Button
                variant="secondary"
                size="sm"
                icon={track.muted ? <VolumeX size={12} /> : <Volume2 size={12} />}
                onClick={() => onUpdateTrack(track.id, { muted: !track.muted })}
              >
                {track.muted ? t("inspector.unmuteTrack") : t("inspector.muteTrack")}
              </Button>
              <Button
                variant="outline-danger"
                size="sm"
                icon={<Trash2 size={12} />}
                onClick={() => onRemoveTrack(track.id)}
              >
                {t("inspector.removeTrack")}
              </Button>
            </div>
          </Section>
        ) : (
          <div className="rounded-xl border border-white/[0.06] bg-white/[0.02] p-3 text-[11.5px] text-muted">
            {t("inspector.selectHint")}
          </div>
        )}

        <Section title={t("inspector.addTrackSection")} icon={CopyPlus}>
          <div className="grid grid-cols-2 gap-1.5">
            <Button variant="secondary" size="sm" onClick={() => onAddTrack("video")}>
              {t("inspector.addVideoTrack")}
            </Button>
            <Button variant="secondary" size="sm" onClick={() => onAddTrack("audio")}>
              {t("inspector.addAudioTrack")}
            </Button>
          </div>
        </Section>

        <Section title={t("inspector.projectSettings")} icon={Film}>
          <div className="grid grid-cols-2 gap-2">
            <NumberField
              label={t("inspector.canvasWidth")}
              value={project.width}
              min={16}
              max={7680}
              onCommit={(width) => onUpdateProject({ width })}
            />
            <NumberField
              label={t("inspector.canvasHeight")}
              value={project.height}
              min={16}
              max={7680}
              onCommit={(height) => onUpdateProject({ height })}
            />
          </div>
          <div className="mt-2">
            <NumberField
              label={t("inspector.frameRate")}
              value={project.fps}
              min={1}
              max={120}
              onCommit={(fps) => onUpdateProject({ fps })}
            />
          </div>
          <div className="mt-2 text-[10px] leading-relaxed text-muted/75">
            {t("inspector.projectSettingsHint")}
          </div>
        </Section>
      </div>
    </aside>
  );
}
