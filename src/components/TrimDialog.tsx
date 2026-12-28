import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode, type SyntheticEvent } from "react";
import { useTranslation } from "react-i18next";
import {
  AudioLines,
  CheckCircle2,
  FileAudio,
  Loader2,
  Play,
  Scissors,
  Video,
} from "lucide-react";
import type {
  AudioFormat,
  EditJobView,
  MediaInfo,
  OutputKind,
  Recording,
  SaveMode,
  TrimMode,
  TrimRequest,
} from "../lib/types";
import { api, normalizeError } from "../lib/ipc";
import {
  MIN_CLIP_MS,
  formatEditorTime,
  isAudioOnlyRecording,
} from "../lib/editor";
import { Button, ErrorPanel, Modal, Notice } from "./ui";
import { cx } from "../lib/format";

interface TrimDialogProps {
  recording: Recording;
  initialMode: "trim" | "audio";
  mediaBase: string;
  jobs: EditJobView[];
  onCancelJob: (id: string) => void;
  onClose: () => void;
  onExported: (job: EditJobView) => void;
  onPlay: (recordingId: string) => void;
  onShowLibrary: () => void;
  notify: (kind: "success" | "error" | "info", message: string) => void;
}

function isTerminal(status: EditJobView["status"]): boolean {
  return status === "succeeded" || status === "failed" || status === "cancelled";
}

function clamp(value: number, min: number, max: number): number {
  return Math.min(Math.max(value, min), max);
}

export function TrimDialog({
  recording,
  initialMode,
  mediaBase,
  jobs,
  onCancelJob,
  onClose,
  onExported,
  onPlay,
  onShowLibrary,
  notify,
}: TrimDialogProps) {
  const { t } = useTranslation(["editorDialogs", "common"]);
  const audioOnlyByContainer = isAudioOnlyRecording(recording);
  const [info, setInfo] = useState<MediaInfo | null>(null);
  const [probing, setProbing] = useState(true);
  const [probeError, setProbeError] = useState<string | null>(null);
  const [outputKind, setOutputKind] = useState<OutputKind>(
    initialMode === "audio" || audioOnlyByContainer ? "audio" : "video",
  );
  const [startMs, setStartMs] = useState(0);
  const [endMs, setEndMs] = useState(Math.max(recording.durationMs, MIN_CLIP_MS));
  const [currentMs, setCurrentMs] = useState(0);
  const [audioFormat, setAudioFormat] = useState<AudioFormat>("m4a");
  const [trimMode, setTrimMode] = useState<TrimMode>("precise");
  const [saveMode, setSaveMode] = useState<SaveMode>("new");
  const [title, setTitle] = useState(
    initialMode === "audio" || audioOnlyByContainer
      ? t("trim.defaultTitle.audio", { title: recording.title })
      : t("trim.defaultTitle.video", { title: recording.title }),
  );
  const [titleTouched, setTitleTouched] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [submitError, setSubmitError] = useState<string | null>(null);
  const [jobId, setJobId] = useState<string | null>(null);
  const [submittedJob, setSubmittedJob] = useState<EditJobView | null>(null);
  const notifiedJobRef = useRef<string | null>(null);
  const videoRef = useRef<HTMLVideoElement | null>(null);
  const audioRef = useRef<HTMLAudioElement | null>(null);

  // Probe the source for accurate duration/stream capabilities.
  useEffect(() => {
    let cancelled = false;
    setProbing(true);
    setProbeError(null);
    api
      .editorProbeSource(recording.id)
      .then((result) => {
        if (cancelled) return;
        setInfo(result);
        const duration = result.durationMs > 0 ? result.durationMs : recording.durationMs;
        setStartMs(0);
        setEndMs(Math.max(duration, MIN_CLIP_MS));
        if (!result.hasVideo && result.hasAudio) setOutputKind("audio");
        else if (result.hasVideo && !result.hasAudio) setOutputKind("video");
      })
      .catch((error) => {
        if (cancelled) return;
        const err = normalizeError(error);
        setProbeError(err.message);
        // Fall back to the library record duration so a simple trim can still be attempted.
        const duration = Math.max(recording.durationMs, MIN_CLIP_MS);
        setStartMs(0);
        setEndMs(duration);
      })
      .finally(() => {
        if (!cancelled) setProbing(false);
      });
    return () => {
      cancelled = true;
    };
  }, [recording.id, recording.durationMs]);

  const durationMs = info ? info.durationMs : recording.durationMs;
  const isVideoSource = info ? info.hasVideo : !audioOnlyByContainer;

  // Default title follows the output kind until the user edits it.
  useEffect(() => {
    if (titleTouched) return;
    setTitle(
      outputKind === "audio"
        ? t("trim.defaultTitle.audio", { title: recording.title })
        : t("trim.defaultTitle.video", { title: recording.title }),
    );
  }, [outputKind, recording.title, titleTouched, t]);

  // Fast mode only applies to video output.
  useEffect(() => {
    if (outputKind === "audio" && trimMode === "fast") setTrimMode("precise");
  }, [outputKind, trimMode]);

  const originalExt = recording.container.toLowerCase();
  const replaceExtOk =
    outputKind === "video"
      ? originalExt === "mp4" || originalExt === "mkv"
      : originalExt === "m4a" || originalExt === "mka" || originalExt === "mp3";
  const kindEligible = info
    ? outputKind === "video"
      ? info.hasVideo
      : info.hasAudio && !info.hasVideo
    : false;
  const canReplace = Boolean(info && replaceExtOk && kindEligible);
  const replaceAudioFormat: AudioFormat = originalExt === "mp3" ? "mp3" : "m4a";

  useEffect(() => {
    if (saveMode === "replace" && !canReplace) setSaveMode("new");
  }, [saveMode, canReplace]);

  const effectiveAudioFormat: AudioFormat | null =
    outputKind === "audio" ? (saveMode === "replace" ? replaceAudioFormat : audioFormat) : null;

  const job = useMemo(() => {
    if (!jobId) return null;
    return jobs.find((j) => j.id === jobId) ?? submittedJob;
  }, [jobs, jobId, submittedJob]);

  const activeJob = Boolean(job && !isTerminal(job.status));
  const succeeded = job?.status === "succeeded";
  const failed = job?.status === "failed" || job?.status === "cancelled";

  useEffect(() => {
    if (!job || !isTerminal(job.status)) return;
    if (notifiedJobRef.current === job.id) return;
    notifiedJobRef.current = job.id;
    if (job.status === "succeeded") onExported(job);
  }, [job, onExported]);

  const closeIfIdle = useCallback(() => {
    if (activeJob) return;
    onClose();
  }, [activeJob, onClose]);

  const resetJob = () => {
    setJobId(null);
    setSubmittedJob(null);
    notifiedJobRef.current = null;
    setSubmitError(null);
  };

  const seekPreview = (seconds: number) => {
    const el = isVideoSource ? videoRef.current : audioRef.current;
    if (el && Number.isFinite(seconds)) {
      try {
        el.currentTime = clamp(seconds, 0, Math.max(0, durationMs / 1000));
      } catch {
        // ignore
      }
    }
  };

  const updateStart = (valueMs: number) => {
    const maxStart = Math.max(0, endMs - MIN_CLIP_MS);
    const next = clamp(Math.round(valueMs), 0, maxStart);
    setStartMs(next);
    seekPreview(next / 1000);
  };

  const updateEnd = (valueMs: number) => {
    const minEnd = Math.min(durationMs, startMs + MIN_CLIP_MS);
    const next = clamp(Math.round(valueMs), minEnd, Math.max(minEnd, durationMs));
    setEndMs(next);
    seekPreview(Math.max(0, next / 1000 - 0.1));
  };

  const setStartFromCurrent = () => {
    updateStart(Math.min(currentMs, endMs - MIN_CLIP_MS));
  };
  const setEndFromCurrent = () => {
    updateEnd(Math.max(currentMs, startMs + MIN_CLIP_MS));
  };

  const rangeError = useMemo(() => {
    if (probing) return null;
    if (!Number.isFinite(startMs) || !Number.isFinite(endMs)) return t("trim.validation.invalidRange");
    if (startMs < 0) return t("trim.validation.negativeStart");
    if (endMs <= startMs) return t("trim.validation.endNotAfterStart");
    if (endMs - startMs < MIN_CLIP_MS) return t("trim.validation.tooShort");
    if (info && endMs > info.durationMs + 50) return t("trim.validation.endBeyondDuration");
    if (outputKind === "video" && info && !info.hasVideo) return t("trim.validation.noVideo");
    if (outputKind === "audio" && info && !info.hasAudio) return t("trim.validation.noAudio");
    return null;
  }, [probing, startMs, endMs, info, outputKind, t]);

  const submit = async () => {
    if (rangeError) {
      notify("error", rangeError);
      return;
    }
    // Release the preview element so a replace job can rename the source file on Windows.
    try {
      videoRef.current?.pause();
      audioRef.current?.pause();
    } catch {
      // pause failures are harmless
    }
    setSubmitting(true);
    setSubmitError(null);
    const request: TrimRequest = {
      sourceId: recording.id,
      startMs: Math.round(startMs),
      endMs: Math.round(endMs),
      outputKind,
      audioFormat: effectiveAudioFormat,
      mode: trimMode,
      saveMode,
      title: title.trim() || null,
    };
    try {
      const created = await api.editorStartTrim(request);
      setSubmittedJob(created);
      setJobId(created.id);
    } catch (error) {
      const err = normalizeError(error);
      setSubmitError(err.message);
      notify("error", err.message);
    } finally {
      setSubmitting(false);
    }
  };

  const previewSrc = `${mediaBase}/media/${recording.id}`;
  const onTimeUpdate = (event: SyntheticEvent<HTMLMediaElement>) => {
    const ms = Math.round(event.currentTarget.currentTime * 1000);
    if (Number.isFinite(ms)) setCurrentMs(ms);
  };

  const modalTitle = succeeded
    ? t("shared.modalTitle.succeeded")
    : activeJob
      ? t("shared.modalTitle.active")
      : failed
        ? t("shared.modalTitle.failed")
        : t("trim.modalTitle.default");
  const subtitle = `${recording.title} · ${formatEditorTime(durationMs, false)}`;

  let footer: ReactNode;
  if (succeeded && job) {
    footer = (
      <>
        <Button variant="secondary" onClick={onShowLibrary}>
          {t("shared.actions.backToLibrary")}
        </Button>
        <Button
          variant="primary"
          icon={<Play size={13} fill="currentColor" />}
          disabled={!job.recordingId}
          onClick={() => job.recordingId && onPlay(job.recordingId)}
        >
          {job.replaced ? t("shared.actions.playOriginal") : t("shared.actions.playResult")}
        </Button>
      </>
    );
  } else if (activeJob && job) {
    footer = (
      <Button variant="outline-danger" onClick={() => onCancelJob(job.id)}>
        {t("shared.actions.cancelExport")}
      </Button>
    );
  } else if (failed) {
    footer = (
      <>
        <Button variant="ghost" onClick={onClose}>
          {t("common:actions.close")}
        </Button>
        <Button variant="primary" onClick={resetJob}>
          {t("shared.actions.backToEdit")}
        </Button>
      </>
    );
  } else {
    footer = (
      <>
        <Button variant="ghost" onClick={onClose} disabled={submitting}>
          {t("common:actions.cancel")}
        </Button>
        <Button
          variant="primary"
          loading={submitting}
          disabled={probing || Boolean(rangeError)}
          icon={!submitting ? outputKind === "audio" ? <FileAudio size={14} /> : <Scissors size={14} /> : undefined}
          onClick={() => void submit()}
        >
          {outputKind === "audio" ? t("trim.actions.exportAudio") : t("trim.actions.startTrim")}
        </Button>
      </>
    );
  }

  const formView = !(succeeded && job) && !(activeJob && job) && !(failed && job);

  return (
    <Modal
      open
      onClose={closeIfIdle}
      title={modalTitle}
      subtitle={subtitle}
      width={formView ? "max-w-6xl" : "max-w-3xl"}
      className={formView ? "h-[min(88vh,800px)]" : undefined}
      bodyClassName={
        formView
          ? "grid min-h-0 flex-1 grid-cols-1 gap-4 overflow-y-auto px-6 py-5 md:grid-cols-[minmax(0,1fr)_260px_280px] md:grid-rows-[minmax(0,1fr)] md:overflow-hidden"
          : undefined
      }
      dismissOnBackdrop={!activeJob}
      footer={footer}
    >
      {succeeded && job ? (
        <div className="flex flex-col items-center gap-3 py-6 text-center">
          <div className="grid h-14 w-14 place-items-center rounded-2xl border border-ok-500/25 bg-ok-500/[0.08] text-ok-400">
            <CheckCircle2 size={26} />
          </div>
          <div className="font-display text-[17px] font-semibold text-paper">
            {job.replaced ? t("shared.success.replacedTitle") : t("shared.success.exportedTitle")}
          </div>
          <p className="max-w-md text-[12.5px] leading-relaxed text-muted">
            {job.replaced
              ? t("trim.success.replacedDescription")
              : t("trim.success.exportedDescription")}
            {job.usedFallback ? ` ${t("trim.success.fallbackNote")}` : ""}
          </p>
          {/* Replaced jobs carry a generic confirmation message that duplicates the heading;
              only show extra notes such as fallback details. */}
          {job.message && (!job.replaced || job.usedFallback) && (
            <div className="text-[11.5px] text-muted/80">{job.message}</div>
          )}
        </div>
      ) : activeJob && job ? (
        <div className="space-y-4 py-4">
          <div className="flex items-center gap-3">
            <Loader2 size={18} className="animate-spin text-info-400" />
            <div className="min-w-0 flex-1">
              <div className="text-[13px] font-medium text-paper">{job.title}</div>
              <div className="text-[11.5px] text-muted">{job.message ?? t("shared.progress.defaultMessage")}</div>
            </div>
            <div className="font-mono text-[13px] text-info-400">{Math.round(job.progress * 100)}%</div>
          </div>
          <div className="h-2 overflow-hidden rounded-full bg-white/[0.07]">
            <div
              className="h-full rounded-full bg-gradient-to-r from-rec-500 to-info-400 transition-[width] duration-300"
              style={{ width: `${Math.max(2, Math.round(job.progress * 100))}%` }}
            />
          </div>
          <div className="flex items-center justify-between text-[11px] text-muted">
            <span>{job.status === "queued" ? t("shared.progress.queued") : t("shared.progress.encoding")}</span>
            {job.speed && <span className="font-mono">{t("shared.progress.speed", { speed: job.speed })}</span>}
          </div>
        </div>
      ) : failed && job ? (
        <div className="space-y-3">
          <ErrorPanel
            title={job.status === "cancelled" ? t("shared.failure.cancelledTitle") : t("shared.failure.failedTitle")}
            message={
              job.status === "cancelled"
                ? t("trim.failure.cancelledMessage")
                : job.error ?? t("common:unknown.error")
            }
            details={job.message}
          />
          <div className="text-[12px] leading-relaxed text-muted">
            {t("trim.failure.hint")}
          </div>
        </div>
      ) : (
        <>
          <div className="flex min-h-0 min-w-0 flex-1 flex-col items-center justify-center gap-2">
              {isVideoSource ? (
                <div
                  data-trim-preview
                  className="relative aspect-video max-h-full min-h-0 w-full shrink overflow-hidden rounded-xl border border-white/[0.07] bg-black"
                >
                  <video
                    ref={videoRef}
                    src={previewSrc}
                    controls
                    playsInline
                    preload="metadata"
                    className="h-full w-full object-contain"
                    onTimeUpdate={onTimeUpdate}
                  />
                </div>
              ) : (
                <div
                  data-trim-preview
                  className="flex aspect-video max-h-full min-h-0 w-full shrink flex-col items-center justify-center gap-3 overflow-hidden rounded-xl border border-white/[0.07] bg-ink-900 px-5"
                >
                  <AudioLines size={30} className="text-ok-400" />
                  <audio
                    ref={audioRef}
                    src={previewSrc}
                    controls
                    preload="metadata"
                    className="w-full max-w-md"
                    onTimeUpdate={onTimeUpdate}
                  />
                </div>
              )}
            <div className="flex w-full flex-wrap items-center gap-2 text-[11.5px] text-muted">
                <span className="font-mono tabular-nums text-paper/80">{t("trim.preview.current", { time: formatEditorTime(currentMs) })}</span>
                <button
                  type="button"
                  onClick={setStartFromCurrent}
                  disabled={probing || currentMs >= endMs - MIN_CLIP_MS}
                  className="rounded-md border border-white/[0.08] bg-white/[0.04] px-2 py-1 text-[11px] text-paper/75 transition-colors hover:bg-white/[0.08] hover:text-paper disabled:cursor-not-allowed disabled:opacity-40"
                >
                  {t("trim.actions.setStart")}
                </button>
                <button
                  type="button"
                  onClick={setEndFromCurrent}
                  disabled={probing || currentMs <= startMs + MIN_CLIP_MS}
                  className="rounded-md border border-white/[0.08] bg-white/[0.04] px-2 py-1 text-[11px] text-paper/75 transition-colors hover:bg-white/[0.08] hover:text-paper disabled:cursor-not-allowed disabled:opacity-40"
                >
                  {t("trim.actions.setEnd")}
                </button>
              </div>
          </div>

          <div
            data-trim-options
            className="no-scrollbar flex min-h-0 flex-col gap-3 overflow-y-auto"
          >
            <div className="rounded-xl border border-white/[0.06] bg-white/[0.025] p-3">
              <div className="mb-2 text-[11px] font-medium uppercase tracking-wider text-muted">{t("trim.range.title")}</div>
              <div className="grid grid-cols-2 gap-2">
                <div>
                  <label className="block text-[11.5px] text-muted">
                    {t("trim.range.startLabel")}
                    <input
                      type="number"
                      min={0}
                      max={Math.max(0, endMs / 1000)}
                      step={0.1}
                      value={Number((startMs / 1000).toFixed(3))}
                      disabled={probing}
                      onChange={(event) => {
                        const value = Number(event.target.value);
                        if (Number.isFinite(value)) updateStart(value * 1000);
                      }}
                      className="input-base mt-1 h-8 font-mono text-[12px]"
                    />
                  </label>
                  <div className="mt-1 font-mono text-[10.5px] text-muted/70">{formatEditorTime(startMs)}</div>
                </div>
                <div>
                  <label className="block text-[11.5px] text-muted">
                    {t("trim.range.endLabel")}
                    <input
                      type="number"
                      min={startMs / 1000}
                      max={durationMs / 1000}
                      step={0.1}
                      value={Number((endMs / 1000).toFixed(3))}
                      disabled={probing}
                      onChange={(event) => {
                        const value = Number(event.target.value);
                        if (Number.isFinite(value)) updateEnd(value * 1000);
                      }}
                      className="input-base mt-1 h-8 font-mono text-[12px]"
                    />
                  </label>
                  <div className="mt-1 font-mono text-[10.5px] text-muted/70">{formatEditorTime(endMs)}</div>
                </div>
              </div>
              <div className="mt-2.5 flex items-center justify-between border-t border-white/[0.06] pt-2.5 text-[11.5px]">
                <span className="text-muted">{t("trim.range.duration")}</span>
                <span className="font-mono text-paper/85">{formatEditorTime(Math.max(0, endMs - startMs))}</span>
              </div>
            </div>
            {probing && (
              <div className="flex items-center gap-2 text-[11.5px] text-muted">
                <Loader2 size={13} className="animate-spin" />
                {t("trim.range.probing")}
              </div>
            )}
            {probeError && <Notice tone="warn">{t("trim.range.probeError", { error: probeError })}</Notice>}

            <div>
              <div className="mb-1.5 text-[11.5px] font-medium text-paper/75">{t("shared.fields.output")}</div>
              <div className="grid grid-cols-2 gap-1 rounded-xl border border-white/[0.07] bg-black/20 p-1">
                {(
                  [
                    { key: "video" as const, label: t("shared.fields.videoMp4"), icon: Video, disabled: info ? !info.hasVideo : false },
                    { key: "audio" as const, label: t("shared.fields.audioOnly"), icon: FileAudio, disabled: info ? !info.hasAudio : false },
                  ]
                ).map((option) => {
                  const Icon = option.icon;
                  const active = outputKind === option.key;
                  return (
                    <button
                      key={option.key}
                      type="button"
                      disabled={option.disabled}
                      onClick={() => setOutputKind(option.key)}
                      className={cx(
                        "inline-flex items-center justify-center gap-1.5 rounded-lg px-2 py-1.5 text-[11.5px] font-medium transition-colors disabled:cursor-not-allowed disabled:opacity-35",
                        active ? "bg-white/[0.1] text-paper shadow-sm" : "text-muted hover:bg-white/[0.04] hover:text-paper/80",
                      )}
                    >
                      <Icon size={12} />
                      {option.label}
                    </button>
                  );
                })}
              </div>
              {outputKind === "audio" && (
                <div className="mt-2 flex items-center gap-2">
                  <span className="text-[11px] text-muted">{t("shared.fields.audioFormat")}</span>
                  {saveMode === "replace" ? (
                    <span className="rounded-md border border-white/[0.08] bg-white/[0.04] px-2 py-1 font-mono text-[11px] text-paper/75">
                      {t("shared.fields.keepOriginalFormat", { format: replaceAudioFormat.toUpperCase() })}
                    </span>
                  ) : (
                    <div className="inline-flex gap-1 rounded-lg border border-white/[0.07] bg-black/20 p-0.5">
                      {(["m4a", "mp3"] as const).map((format) => (
                        <button
                          key={format}
                          type="button"
                          onClick={() => setAudioFormat(format)}
                          className={cx(
                            "rounded-md px-2.5 py-1 font-mono text-[11px] transition-colors",
                            audioFormat === format
                              ? "bg-white/[0.1] text-paper"
                              : "text-muted hover:text-paper/80",
                          )}
                        >
                          {format.toUpperCase()}
                        </button>
                      ))}
                    </div>
                  )}
                </div>
              )}
            </div>

            <div>
              <div className="mb-1.5 text-[11.5px] font-medium text-paper/75">{t("trim.mode.title")}</div>
              <div className="grid grid-cols-2 gap-1 rounded-xl border border-white/[0.07] bg-black/20 p-1">
                {(
                  [
                    { key: "precise" as const, label: t("trim.mode.precise") },
                    { key: "fast" as const, label: t("trim.mode.fast") },
                  ]
                ).map((option) => {
                  const disabled = option.key === "fast" && outputKind === "audio";
                  const active = trimMode === option.key;
                  return (
                    <button
                      key={option.key}
                      type="button"
                      disabled={disabled}
                      onClick={() => setTrimMode(option.key)}
                      className={cx(
                        "rounded-lg px-2 py-1.5 text-[11.5px] font-medium transition-colors disabled:cursor-not-allowed disabled:opacity-35",
                        active ? "bg-white/[0.1] text-paper shadow-sm" : "text-muted hover:bg-white/[0.04] hover:text-paper/80",
                      )}
                    >
                      {option.label}
                    </button>
                  );
                })}
              </div>
              <div className="mt-1.5 text-[10.5px] leading-relaxed text-muted">
                {trimMode === "fast"
                  ? t("trim.mode.fastHint")
                  : t("trim.mode.preciseHint")}
              </div>
            </div>
            {rangeError && <Notice tone="warn">{rangeError}</Notice>}
            {submitError && <ErrorPanel title={t("shared.errors.startFailed")} message={submitError} compact />}
          </div>

          <div
            data-trim-save
            className="no-scrollbar flex min-h-0 flex-col gap-3 overflow-y-auto"
          >
            <div>
              <div className="mb-1.5 text-[11.5px] font-medium text-paper/75">{t("shared.fields.saveMode")}</div>
              <div className="space-y-1.5">
                <label
                  className={cx(
                    "flex cursor-pointer items-start gap-2 rounded-lg border px-2.5 py-2 text-[12px] transition-colors",
                    saveMode === "new"
                      ? "border-rec-500/35 bg-rec-500/[0.08] text-paper"
                      : "border-white/[0.07] bg-white/[0.02] text-paper/70 hover:bg-white/[0.04]",
                  )}
                >
                  <input
                    type="radio"
                    name="trim-save-mode"
                    checked={saveMode === "new"}
                    onChange={() => setSaveMode("new")}
                    className="mt-0.5 accent-[var(--color-rec-500)]"
                  />
                  <span>
                    <span className="font-medium">{t("shared.fields.saveAsNew")}</span>
                    <span className="block text-[10.5px] leading-relaxed text-muted">{t("trim.save.newHint")}</span>
                  </span>
                </label>
                <label
                  className={cx(
                    "flex items-start gap-2 rounded-lg border px-2.5 py-2 text-[12px] transition-colors",
                    !canReplace
                      ? "cursor-not-allowed border-white/[0.05] bg-white/[0.015] text-muted/50"
                      : saveMode === "replace"
                        ? "cursor-pointer border-warn-400/35 bg-warn-400/[0.08] text-paper"
                        : "cursor-pointer border-white/[0.07] bg-white/[0.02] text-paper/70 hover:bg-white/[0.04]",
                  )}
                >
                  <input
                    type="radio"
                    name="trim-save-mode"
                    checked={saveMode === "replace"}
                    disabled={!canReplace}
                    onChange={() => canReplace && setSaveMode("replace")}
                    className="mt-0.5 accent-[var(--color-warn-400)]"
                  />
                  <span>
                    <span className="font-medium">{t("shared.fields.replaceOriginal")}</span>
                    <span className="block text-[10.5px] leading-relaxed text-muted">
                      {canReplace
                        ? t("trim.save.replaceHint")
                        : outputKind === "audio" && info?.hasVideo
                          ? t("trim.save.replaceUnavailableAudio")
                          : t("trim.save.replaceUnavailableGeneric")}
                    </span>
                  </span>
                </label>
              </div>
            </div>

            <div>
              <div className="mb-1.5 text-[11.5px] font-medium text-paper/75">{t("shared.fields.name")}</div>
              <input
                value={title}
                maxLength={120}
                onChange={(event) => {
                  setTitleTouched(true);
                  setTitle(event.target.value);
                }}
                placeholder={t("shared.fields.namePlaceholder")}
                className="input-base h-9 text-[12.5px]"
              />
              <div className="mt-1.5 text-[10.5px] leading-relaxed text-muted">
                {t("trim.name.hint")}
              </div>
            </div>
          </div>
        </>
      )}
    </Modal>
  );
}
