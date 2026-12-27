import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode, type SyntheticEvent } from "react";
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
      ? `${recording.title} 音频`
      : `${recording.title} 剪辑`,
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
    setTitle(`${recording.title} ${outputKind === "audio" ? "音频" : "剪辑"}`);
  }, [outputKind, recording.title, titleTouched]);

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
    if (!Number.isFinite(startMs) || !Number.isFinite(endMs)) return "请输入有效的起止时间";
    if (startMs < 0) return "起点不能小于 0";
    if (endMs <= startMs) return "终点必须晚于起点";
    if (endMs - startMs < MIN_CLIP_MS) return "裁剪片段至少需要 0.1 秒";
    if (info && endMs > info.durationMs + 50) return "终点超出素材时长";
    if (outputKind === "video" && info && !info.hasVideo) return "该素材没有视频，无法导出视频";
    if (outputKind === "audio" && info && !info.hasAudio) return "该素材没有音频，无法导出音频";
    return null;
  }, [probing, startMs, endMs, info, outputKind]);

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

  const modalTitle = succeeded ? "导出完成" : activeJob ? "正在导出" : failed ? "导出未完成" : "裁剪 / 导出音频";
  const subtitle = `${recording.title} · ${formatEditorTime(durationMs, false)}`;

  let footer: ReactNode;
  if (succeeded && job) {
    footer = (
      <>
        <Button variant="secondary" onClick={onShowLibrary}>
          返回资料库
        </Button>
        <Button
          variant="primary"
          icon={<Play size={13} fill="currentColor" />}
          disabled={!job.recordingId}
          onClick={() => job.recordingId && onPlay(job.recordingId)}
        >
          {job.replaced ? "播放原录制" : "播放成片"}
        </Button>
      </>
    );
  } else if (activeJob && job) {
    footer = (
      <Button variant="outline-danger" onClick={() => onCancelJob(job.id)}>
        取消导出
      </Button>
    );
  } else if (failed) {
    footer = (
      <>
        <Button variant="ghost" onClick={onClose}>
          关闭
        </Button>
        <Button variant="primary" onClick={resetJob}>
          返回修改
        </Button>
      </>
    );
  } else {
    footer = (
      <>
        <Button variant="ghost" onClick={onClose} disabled={submitting}>
          取消
        </Button>
        <Button
          variant="primary"
          loading={submitting}
          disabled={probing || Boolean(rangeError)}
          icon={!submitting ? outputKind === "audio" ? <FileAudio size={14} /> : <Scissors size={14} /> : undefined}
          onClick={() => void submit()}
        >
          {outputKind === "audio" ? "导出音频" : "开始裁剪"}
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
            {job.replaced ? "已替换原录制" : "已导出并加入资料库"}
          </div>
          <p className="max-w-md text-[12.5px] leading-relaxed text-muted">
            {job.replaced
              ? "原文件已更新，时长、大小与缩略图已同步刷新。"
              : "新条目已保存到资料库，可以立即播放或继续剪辑。"}
            {job.usedFallback ? " 快速无损裁剪不可用，已自动改用精确重编码。" : ""}
          </p>
          {job.message && job.message !== "已替换原录制" && (
            <div className="text-[11.5px] text-muted/80">{job.message}</div>
          )}
        </div>
      ) : activeJob && job ? (
        <div className="space-y-4 py-4">
          <div className="flex items-center gap-3">
            <Loader2 size={18} className="animate-spin text-info-400" />
            <div className="min-w-0 flex-1">
              <div className="text-[13px] font-medium text-paper">{job.title}</div>
              <div className="text-[11.5px] text-muted">{job.message ?? "正在导出…"}</div>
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
            <span>{job.status === "queued" ? "排队等待中，前面还有其他导出任务" : "正在编码，请保持应用运行"}</span>
            {job.speed && <span className="font-mono">速度 {job.speed}</span>}
          </div>
        </div>
      ) : failed && job ? (
        <div className="space-y-3">
          <ErrorPanel
            title={job.status === "cancelled" ? "已取消导出" : "导出失败"}
            message={job.status === "cancelled" ? "任务已取消，没有生成新文件。" : job.error ?? "未知错误"}
            details={job.message}
          />
          <div className="text-[12px] leading-relaxed text-muted">
            可以调整参数后重试；如果原文件正被播放器占用，请先停止播放再选择替换原录制。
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
                <span className="font-mono tabular-nums text-paper/80">当前 {formatEditorTime(currentMs)}</span>
                <button
                  type="button"
                  onClick={setStartFromCurrent}
                  disabled={probing || currentMs >= endMs - MIN_CLIP_MS}
                  className="rounded-md border border-white/[0.08] bg-white/[0.04] px-2 py-1 text-[11px] text-paper/75 transition-colors hover:bg-white/[0.08] hover:text-paper disabled:cursor-not-allowed disabled:opacity-40"
                >
                  设为起点
                </button>
                <button
                  type="button"
                  onClick={setEndFromCurrent}
                  disabled={probing || currentMs <= startMs + MIN_CLIP_MS}
                  className="rounded-md border border-white/[0.08] bg-white/[0.04] px-2 py-1 text-[11px] text-paper/75 transition-colors hover:bg-white/[0.08] hover:text-paper disabled:cursor-not-allowed disabled:opacity-40"
                >
                  设为终点
                </button>
              </div>
          </div>

          <div
            data-trim-options
            className="no-scrollbar flex min-h-0 flex-col gap-3 overflow-y-auto"
          >
            <div className="rounded-xl border border-white/[0.06] bg-white/[0.025] p-3">
              <div className="mb-2 text-[11px] font-medium uppercase tracking-wider text-muted">裁剪范围</div>
              <div className="grid grid-cols-2 gap-2">
                <div>
                  <label className="block text-[11.5px] text-muted">
                    起点（秒）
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
                    终点（秒）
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
                <span className="text-muted">片段时长</span>
                <span className="font-mono text-paper/85">{formatEditorTime(Math.max(0, endMs - startMs))}</span>
              </div>
            </div>
            {probing && (
              <div className="flex items-center gap-2 text-[11.5px] text-muted">
                <Loader2 size={13} className="animate-spin" />
                正在读取素材信息…
              </div>
            )}
            {probeError && <Notice tone="warn">读取素材信息失败：{probeError}</Notice>}

            <div>
              <div className="mb-1.5 text-[11.5px] font-medium text-paper/75">输出内容</div>
              <div className="grid grid-cols-2 gap-1 rounded-xl border border-white/[0.07] bg-black/20 p-1">
                {(
                  [
                    { key: "video" as const, label: "视频（MP4）", icon: Video, disabled: info ? !info.hasVideo : false },
                    { key: "audio" as const, label: "仅音频", icon: FileAudio, disabled: info ? !info.hasAudio : false },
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
                  <span className="text-[11px] text-muted">音频格式</span>
                  {saveMode === "replace" ? (
                    <span className="rounded-md border border-white/[0.08] bg-white/[0.04] px-2 py-1 font-mono text-[11px] text-paper/75">
                      {replaceAudioFormat.toUpperCase()}（保持原格式）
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
              <div className="mb-1.5 text-[11.5px] font-medium text-paper/75">裁剪方式</div>
              <div className="grid grid-cols-2 gap-1 rounded-xl border border-white/[0.07] bg-black/20 p-1">
                {(
                  [
                    { key: "precise" as const, label: "精确（重编码）" },
                    { key: "fast" as const, label: "快速无损" },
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
                  ? "不重新编码、导出很快；切点会吸附到最近关键帧，实际起止时间可能偏移几秒。失败时自动回退到精确重编码。"
                  : "逐帧精确裁剪，兼容任意编码与音频提取；耗时取决于片段长度。"}
              </div>
            </div>
            {rangeError && <Notice tone="warn">{rangeError}</Notice>}
            {submitError && <ErrorPanel title="无法开始导出" message={submitError} compact />}
          </div>

          <div
            data-trim-save
            className="no-scrollbar flex min-h-0 flex-col gap-3 overflow-y-auto"
          >
            <div>
              <div className="mb-1.5 text-[11.5px] font-medium text-paper/75">保存方式</div>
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
                    <span className="font-medium">另存为新录制</span>
                    <span className="block text-[10.5px] leading-relaxed text-muted">保留原文件，结果作为新条目进入资料库。</span>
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
                    <span className="font-medium">替换原录制</span>
                    <span className="block text-[10.5px] leading-relaxed text-muted">
                      {canReplace
                        ? "用裁剪结果覆盖原文件并更新资料库（时长、大小、缩略图）；请先停止播放原文件。"
                        : outputKind === "audio" && info?.hasVideo
                          ? "从视频提取音频不能替换原视频，请另存为新录制。"
                          : "仅单段裁剪且保持原文件容器格式时可用。"}
                    </span>
                  </span>
                </label>
              </div>
            </div>

            <div>
              <div className="mb-1.5 text-[11.5px] font-medium text-paper/75">名称</div>
              <input
                value={title}
                maxLength={120}
                onChange={(event) => {
                  setTitleTouched(true);
                  setTitle(event.target.value);
                }}
                placeholder="导出文件的名称"
                className="input-base h-9 text-[12.5px]"
              />
              <div className="mt-1.5 text-[10.5px] leading-relaxed text-muted">
                新条目会继承来源录制的作者、插件与来源网址；保存到原录制所在文件夹。
              </div>
            </div>
          </div>
        </>
      )}
    </Modal>
  );
}
