import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import {
  CheckCircle2,
  Download,
  FileAudio,
  Film,
  FolderOpen,
  Loader2,
  Play,
  Video,
} from "lucide-react";
import type {
  AudioFormat,
  EditJobView,
  EditProject,
  ExportRequest,
  MediaInfo,
  OutputKind,
  Recording,
  SaveMode,
} from "../../lib/types";
import { api, normalizeError } from "../../lib/ipc";
import {
  canReplaceOriginal,
  cloneProject,
  formatEditorTime,
  projectDurationMs,
} from "../../lib/editor";
import { Button, ErrorPanel, Modal, Notice } from "../ui";
import { cx } from "../../lib/format";

interface ExportDialogProps {
  project: EditProject;
  infoById: Record<string, MediaInfo>;
  recordingsById: Record<string, Recording>;
  jobs: EditJobView[];
  onCancelJob: (id: string) => void;
  onClose: () => void;
  onJobStarted: (job: EditJobView, request: ExportRequest) => void;
  onPlayRecording: (recordingId: string) => void;
  onReturnToLibrary: () => void;
}

interface SizeOption {
  key: "project" | "1080" | "720";
  label: string;
  width: number;
  height: number;
}

const FPS_OPTIONS = [24, 25, 30, 60];

function isTerminal(status: EditJobView["status"]): boolean {
  return status === "succeeded" || status === "failed" || status === "cancelled";
}

function evenDim(value: number): number {
  return Math.min(7680, Math.max(16, Math.round(value / 2) * 2));
}

function buildSizeOptions(project: EditProject): SizeOption[] {
  const aspect = project.width / project.height;
  const scale = (shortEdge: number) => {
    const width = aspect >= 1 ? shortEdge * aspect : shortEdge;
    const height = aspect >= 1 ? shortEdge : shortEdge / aspect;
    return { width: evenDim(width), height: evenDim(height) };
  };
  const p1080 = scale(1080);
  const p720 = scale(720);
  return [
    { key: "project", label: `${project.width}×${project.height}`, width: project.width, height: project.height },
    { key: "1080", label: `1080p · ${p1080.width}×${p1080.height}`, width: p1080.width, height: p1080.height },
    { key: "720", label: `720p · ${p720.width}×${p720.height}`, width: p720.width, height: p720.height },
  ];
}

/** The recording that would be overwritten, when the project is replace-eligible. */
function replaceTarget(project: EditProject): string | null {
  const clips = project.tracks.flatMap((track) => track.clips);
  return clips.length === 1 ? clips[0].sourceId : null;
}

export function ExportDialog({
  project,
  infoById,
  recordingsById,
  jobs,
  onCancelJob,
  onClose,
  onJobStarted,
  onPlayRecording,
  onReturnToLibrary,
}: ExportDialogProps) {
  const { t } = useTranslation(["editorDialogs", "common"]);
  const [title, setTitle] = useState(project.name.trim() || t("export.defaultTitle"));
  const [outputKind, setOutputKind] = useState<OutputKind>("video");
  const [audioFormat, setAudioFormat] = useState<AudioFormat>("m4a");
  const [sizeKey, setSizeKey] = useState<SizeOption["key"]>("project");
  const [fps, setFps] = useState(project.fps);
  const [saveMode, setSaveMode] = useState<SaveMode>("new");
  const [submitting, setSubmitting] = useState(false);
  const [submitError, setSubmitError] = useState<string | null>(null);
  const [jobId, setJobId] = useState<string | null>(null);
  const [snapshot, setSnapshot] = useState<EditJobView | null>(null);
  const submittedRef = useRef(false);

  const sizes = useMemo(() => buildSizeOptions(project), [project]);
  const size = sizes.find((item) => item.key === sizeKey) ?? sizes[0];
  const durationMs = projectDurationMs(project);

  const replaceable = canReplaceOriginal(project, outputKind, infoById);
  const targetId = replaceTarget(project);
  const targetRecording = targetId ? recordingsById[targetId] ?? null : null;
  const originalExt = (targetRecording?.container ?? "").toLowerCase();
  const replaceAudioFormat: AudioFormat = originalExt === "mp3" ? "mp3" : "m4a";

  useEffect(() => {
    if (saveMode === "replace" && !replaceable) setSaveMode("new");
  }, [replaceable, saveMode]);

  const job = useMemo(() => {
    if (!jobId) return null;
    return jobs.find((item) => item.id === jobId) ?? snapshot;
  }, [jobId, jobs, snapshot]);

  const active = Boolean(job && !isTerminal(job.status));
  const succeeded = job?.status === "succeeded";
  const failed = job?.status === "failed" || job?.status === "cancelled";

  const effectiveAudioFormat: AudioFormat | null =
    outputKind === "audio" ? (saveMode === "replace" ? replaceAudioFormat : audioFormat) : null;

  const closeIfIdle = () => {
    if (active || submitting) return;
    onClose();
  };

  const submit = async () => {
    setSubmitting(true);
    setSubmitError(null);
    const exportProject = cloneProject(project);
    exportProject.width = size.width;
    exportProject.height = size.height;
    exportProject.fps = fps;
    const request: ExportRequest = {
      project: exportProject,
      outputKind,
      audioFormat: effectiveAudioFormat,
      saveMode,
      title: title.trim() || null,
    };
    try {
      const created = await api.editorStartExport(request);
      submittedRef.current = true;
      setSnapshot(created);
      setJobId(created.id);
      onJobStarted(created, request);
    } catch (error) {
      setSubmitError(normalizeError(error).message);
    } finally {
      setSubmitting(false);
    }
  };

  let footer: ReactNode;
  if (succeeded && job) {
    footer = (
      <>
        <Button variant="secondary" icon={<FolderOpen size={13} />} onClick={onReturnToLibrary}>
          {t("shared.actions.backToLibrary")}
        </Button>
        {!job.replaced && (
          <Button variant="ghost" onClick={onClose}>
            {t("export.actions.continueEditing")}
          </Button>
        )}
        <Button
          variant="primary"
          icon={<Play size={13} fill="currentColor" />}
          disabled={!job.recordingId}
          onClick={() => job.recordingId && onPlayRecording(job.recordingId)}
        >
          {job.replaced ? t("shared.actions.playOriginal") : t("shared.actions.playResult")}
        </Button>
      </>
    );
  } else if (active && job) {
    footer = (
      <Button variant="outline-danger" onClick={() => onCancelJob(job.id)}>
        {t("shared.actions.cancelExport")}
      </Button>
    );
  } else if (failed && job) {
    footer = (
      <>
        <Button variant="ghost" onClick={onClose}>
          {t("common:actions.close")}
        </Button>
        <Button
          variant="primary"
          onClick={() => {
            setJobId(null);
            setSnapshot(null);
            setSubmitError(null);
          }}
        >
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
          disabled={durationMs <= 0}
          icon={!submitting ? <Download size={14} /> : undefined}
          onClick={() => void submit()}
        >
          {t("export.actions.startExport")}
        </Button>
      </>
    );
  }

  const modalTitle = succeeded
    ? t("shared.modalTitle.succeeded")
    : active
      ? t("shared.modalTitle.active")
      : failed
        ? t("shared.modalTitle.failed")
        : t("export.modalTitle.default");

  return (
    <Modal
      open
      onClose={closeIfIdle}
      title={modalTitle}
      subtitle={`${project.name || t("export.untitledProject")} · ${formatEditorTime(durationMs)}`}
      width="max-w-2xl"
      dismissOnBackdrop={!active}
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
              ? t("export.success.replacedDescription")
              : t("export.success.exportedDescription")}
          </p>
          {job.message && <div className="text-[11.5px] text-muted/80">{job.message}</div>}
        </div>
      ) : active && job ? (
        <div className="space-y-4 py-4">
          <div className="flex items-center gap-3">
            <Loader2 size={18} className="animate-spin text-info-400" />
            <div className="min-w-0 flex-1">
              <div className="truncate text-[13px] font-medium text-paper">{job.title}</div>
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
            <span>
              {job.status === "queued" ? t("shared.progress.queued") : t("shared.progress.encoding")}
            </span>
            {job.speed && <span className="font-mono">{t("shared.progress.speed", { speed: job.speed })}</span>}
          </div>
          {saveMode === "replace" && (
            <Notice tone="info">{t("export.notice.replacePreview")}</Notice>
          )}
        </div>
      ) : failed && job ? (
        <div className="space-y-3">
          <ErrorPanel
            title={job.status === "cancelled" ? t("shared.failure.cancelledTitle") : t("shared.failure.failedTitle")}
            message={
              job.status === "cancelled"
                ? t("export.failure.cancelledMessage")
                : job.error ?? t("common:unknown.error")
            }
            details={job.message}
          />
          <div className="text-[12px] leading-relaxed text-muted">
            {t("export.failure.hint")}
          </div>
        </div>
      ) : (
        <div className="space-y-3.5">
          <div className="grid gap-3 sm:grid-cols-2">
            <label className="block">
              <span className="mb-1.5 block text-[11.5px] font-medium text-paper/75">{t("shared.fields.name")}</span>
              <input
                value={title}
                maxLength={120}
                onChange={(event) => setTitle(event.target.value)}
                placeholder={t("shared.fields.namePlaceholder")}
                className="input-base h-9 text-[12.5px]"
              />
            </label>
            <div>
              <span className="mb-1.5 block text-[11.5px] font-medium text-paper/75">{t("shared.fields.output")}</span>
              <div className="grid grid-cols-2 gap-1 rounded-xl border border-white/[0.07] bg-black/20 p-1">
                {(
                  [
                    { key: "video" as const, label: t("export.outputVideo"), icon: Video },
                    { key: "audio" as const, label: t("shared.fields.audioOnly"), icon: FileAudio },
                  ]
                ).map((option) => {
                  const Icon = option.icon;
                  const selected = outputKind === option.key;
                  return (
                    <button
                      key={option.key}
                      type="button"
                      onClick={() => setOutputKind(option.key)}
                      className={cx(
                        "inline-flex items-center justify-center gap-1.5 rounded-lg px-2 py-1.5 text-[11.5px] font-medium transition-colors",
                        selected
                          ? "bg-white/[0.1] text-paper shadow-sm"
                          : "text-muted hover:bg-white/[0.04] hover:text-paper/80",
                      )}
                    >
                      <Icon size={12} />
                      {option.label}
                    </button>
                  );
                })}
              </div>
            </div>
          </div>

          {outputKind === "audio" && (
            <div className="flex items-center gap-2">
              <span className="text-[11.5px] text-muted">{t("shared.fields.audioFormat")}</span>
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
                        audioFormat === format ? "bg-white/[0.1] text-paper" : "text-muted hover:text-paper/80",
                      )}
                    >
                      {format.toUpperCase()}
                    </button>
                  ))}
                </div>
              )}
            </div>
          )}

          <div className="grid gap-3 sm:grid-cols-2">
            <label className="block">
              <span className="mb-1.5 block text-[11.5px] font-medium text-paper/75">{t("export.resolution.label")}</span>
              <select
                value={sizeKey}
                onChange={(event) => setSizeKey(event.target.value as SizeOption["key"])}
                className="input-base h-9 text-[12px]"
              >
                {sizes.map((option) => (
                  <option key={option.key} value={option.key}>
                    {option.key === "project"
                      ? t("export.resolution.projectCanvas", { label: option.label })
                      : option.label}
                  </option>
                ))}
              </select>
            </label>
            <label className="block">
              <span className="mb-1.5 block text-[11.5px] font-medium text-paper/75">{t("export.frameRate.label")}</span>
              <select
                value={fps}
                onChange={(event) => setFps(Number(event.target.value))}
                className="input-base h-9 font-mono text-[12px]"
              >
                {[...new Set([project.fps, ...FPS_OPTIONS])]
                  .sort((a, b) => a - b)
                  .map((option) => (
                    <option key={option} value={option}>
                      {option === project.fps
                        ? t("export.frameRate.optionProject", { fps: option })
                        : t("export.frameRate.option", { fps: option })}
                    </option>
                  ))}
              </select>
            </label>
          </div>

          <div>
            <span className="mb-1.5 block text-[11.5px] font-medium text-paper/75">{t("shared.fields.saveMode")}</span>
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
                  name="export-save-mode"
                  checked={saveMode === "new"}
                  onChange={() => setSaveMode("new")}
                  className="mt-0.5 accent-[var(--color-rec-500)]"
                />
                <span>
                  <span className="font-medium">{t("shared.fields.saveAsNew")}</span>
                  <span className="block text-[10.5px] leading-relaxed text-muted">
                    {t("export.save.newHint")}
                  </span>
                </span>
              </label>
              <label
                className={cx(
                  "flex items-start gap-2 rounded-lg border px-2.5 py-2 text-[12px] transition-colors",
                  !replaceable
                    ? "cursor-not-allowed border-white/[0.05] bg-white/[0.015] text-muted/50"
                    : saveMode === "replace"
                      ? "cursor-pointer border-warn-400/35 bg-warn-400/[0.08] text-paper"
                      : "cursor-pointer border-white/[0.07] bg-white/[0.02] text-paper/70 hover:bg-white/[0.04]",
                )}
              >
                <input
                  type="radio"
                  name="export-save-mode"
                  checked={saveMode === "replace"}
                  disabled={!replaceable}
                  onChange={() => replaceable && setSaveMode("replace")}
                  className="mt-0.5 accent-[var(--color-warn-400)]"
                />
                <span>
                  <span className="font-medium">{t("shared.fields.replaceOriginal")}</span>
                  <span className="block text-[10.5px] leading-relaxed text-muted">
                    {replaceable
                      ? t("export.save.replaceHint", {
                          title: targetRecording?.title ?? t("export.save.originalRecording"),
                        })
                      : outputKind === "audio"
                        ? t("export.save.replaceUnavailableAudio")
                        : t("export.save.replaceUnavailableGeneric")}
                  </span>
                </span>
              </label>
            </div>
          </div>

          <div className="flex items-center gap-2 rounded-xl border border-white/[0.06] bg-white/[0.02] px-3 py-2 text-[11px] text-muted">
            <Film size={12} className="shrink-0 text-paper/40" />
            <span>
              {size.width}×{size.height} · {fps}fps · {formatEditorTime(durationMs)} ·{" "}
              {outputKind === "video" ? "H.264 + AAC" : (effectiveAudioFormat ?? "m4a").toUpperCase()}
            </span>
          </div>

          {submitError && <ErrorPanel title={t("shared.errors.startFailed")} message={submitError} compact />}
        </div>
      )}
    </Modal>
  );
}
