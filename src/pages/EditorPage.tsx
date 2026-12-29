import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { ArrowLeft, Download, Redo2, Scissors, Undo2 } from "lucide-react";
import type {
  Bootstrap,
  EditJobView,
  EditProject,
  ExportRequest,
  MediaInfo,
  PageKey,
  Recording,
  SaveMode,
  TrackKind,
} from "../lib/types";
import { api, normalizeError } from "../lib/ipc";
import {
  MAX_PX_PER_MS,
  MIN_PX_PER_MS,
  addClipFromSource,
  addTrack,
  duplicateClipToNewTrack,
  findClip,
  findTrack,
  moveClip,
  newEmptyProject,
  pasteClipAt,
  projectClipCount,
  projectDurationMs,
  removeClip,
  removeTrack,
  splitClipAt,
  trimClipEdge,
  updateClip,
  updateProjectSettings,
  updateTrack,
  type ClipClipboard,
  type EditResult,
} from "../lib/editor";
import { MediaBin } from "../components/editor/MediaBin";
import { PreviewStage } from "../components/editor/PreviewStage";
import { Timeline } from "../components/editor/Timeline";
import { Inspector } from "../components/editor/Inspector";
import { ExportDialog } from "../components/editor/ExportDialog";
import { useTimelinePlayer } from "../components/editor/useTimelinePlayer";
import { ContextMenu, type ContextMenuItem, type MenuAnchor } from "../components/ContextMenu";
import { Button } from "../components/ui";
import { cx } from "../lib/format";

const HISTORY_LIMIT = 50;
const DEFAULT_PX_PER_MS = 0.04;

interface EditorPageProps {
  bootstrap: Bootstrap;
  jobs: EditJobView[];
  onCancelJob: (id: string) => void;
  seedSourceIds: string[] | null;
  onSeedConsumed: () => void;
  onDirtyChange: (dirty: boolean) => void;
  onNavigate: (page: PageKey) => void;
  onPlayRecording: (recordingId: string) => void;
  notify: (kind: "success" | "error" | "info", message: string) => void;
}

interface MenuState {
  anchor: MenuAnchor;
  clipId: string | null;
  trackId: string | null;
}

interface ActiveExport {
  jobId: string;
  saveMode: SaveMode;
  snapshot: EditJobView;
}

function isTerminal(status: EditJobView["status"]): boolean {
  return status === "succeeded" || status === "failed" || status === "cancelled";
}

function isFormTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  const tag = target.tagName;
  return tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT" || target.isContentEditable;
}

export function EditorPage({
  bootstrap,
  jobs,
  onCancelJob,
  seedSourceIds,
  onSeedConsumed,
  onDirtyChange,
  onNavigate,
  onPlayRecording,
  notify,
}: EditorPageProps) {
  const { t } = useTranslation(["editor", "common"]);
  const [project, setProject] = useState<EditProject>(() => newEmptyProject());
  const [past, setPast] = useState<EditProject[]>([]);
  const [future, setFuture] = useState<EditProject[]>([]);
  const [baseline, setBaseline] = useState<string | null>(null);
  const [selectedTrackId, setSelectedTrackId] = useState<string | null>(null);
  const [selectedClipId, setSelectedClipId] = useState<string | null>(null);
  const [clipboard, setClipboard] = useState<ClipClipboard | null>(null);
  const [pxPerMs, setPxPerMs] = useState(DEFAULT_PX_PER_MS);
  const [infoById, setInfoById] = useState<Record<string, MediaInfo>>({});
  const [addingId, setAddingId] = useState<string | null>(null);
  const [failedThumbs, setFailedThumbs] = useState<Set<string>>(new Set());
  const [menu, setMenu] = useState<MenuState | null>(null);
  const [exportOpen, setExportOpen] = useState(false);
  const [activeExport, setActiveExport] = useState<ActiveExport | null>(null);
  const [suspended, setSuspended] = useState(false);
  const [nameDraft, setNameDraft] = useState(project.name);
  const timelineWrapRef = useRef<HTMLDivElement | null>(null);
  const projectRef = useRef(project);
  projectRef.current = project;
  const pastRef = useRef(past);
  pastRef.current = past;
  const futureRef = useRef(future);
  futureRef.current = future;
  const seededRef = useRef(false);

  const player = useTimelinePlayer(project, suspended);
  const recordingsById = useMemo(() => {
    const map: Record<string, Recording> = {};
    for (const rec of bootstrap.library) map[rec.id] = rec;
    return map;
  }, [bootstrap.library]);

  const clipCount = projectClipCount(project);
  const dirty = baseline !== null && JSON.stringify(project) !== baseline;

  useEffect(() => {
    onDirtyChange(dirty);
  }, [dirty, onDirtyChange]);

  useEffect(() => {
    setNameDraft(project.name);
  }, [project.name]);

  // Seed the project from the library recordings the user opened in the editor.
  useEffect(() => {
    if (seededRef.current) return;
    seededRef.current = true;

    const run = async () => {
      const ids = seedSourceIds ?? [];
      let next = newEmptyProject();
      const infos: Record<string, MediaInfo> = {};
      let firstVideoInfo: MediaInfo | null = null;

      for (const id of ids) {
        const recording = bootstrap.library.find((rec) => rec.id === id);
        if (!recording) continue;
        try {
          const info = await api.editorProbeSource(id);
          infos[id] = info;
          if (!firstVideoInfo && info.hasVideo) firstVideoInfo = info;
          const result = addClipFromSource(next, { recording, info });
          if (result.ok) next = result.project;
        } catch (error) {
          notify("error", normalizeError(error).message);
        }
      }

      const firstName = ids
        .map((id) => bootstrap.library.find((rec) => rec.id === id)?.title)
        .find((title): title is string => Boolean(title));
      if (firstName) next = { ...next, name: t("page.derivedName", { name: firstName }) };
      if (firstVideoInfo) {
        next = updateProjectSettings(next, {
          width: firstVideoInfo.width ?? next.width,
          height: firstVideoInfo.height ?? next.height,
          fps: firstVideoInfo.fps ?? next.fps,
        });
      }

      setInfoById((prev) => ({ ...prev, ...infos }));
      projectRef.current = next;
      setProject(next);
      setBaseline(JSON.stringify(next));
      setSelectedTrackId(next.tracks[0]?.id ?? null);
      setSelectedClipId(null);
      onSeedConsumed();
    };

    void run();
  }, [bootstrap.library, notify, onSeedConsumed, seedSourceIds]);

  const apply = useCallback((next: EditProject) => {
    const current = projectRef.current;
    setPast((prev) => [...prev, current].slice(-HISTORY_LIMIT));
    setFuture([]);
    projectRef.current = next;
    setProject(next);
  }, []);

  const commit = useCallback(
    (result: EditResult) => {
      if (!result.ok) {
        notify("error", result.error);
        return false;
      }
      apply(result.project);
      return true;
    },
    [apply, notify],
  );

  const undo = useCallback(() => {
    const prev = pastRef.current;
    if (!prev.length) return;
    const previous = prev[prev.length - 1];
    const current = projectRef.current;
    setPast(prev.slice(0, -1));
    setFuture((next) => [current, ...next].slice(0, HISTORY_LIMIT));
    projectRef.current = previous;
    setProject(previous);
  }, []);

  const redo = useCallback(() => {
    const next = futureRef.current;
    if (!next.length) return;
    const restored = next[0];
    const current = projectRef.current;
    setFuture(next.slice(1));
    setPast((prev) => [...prev, current].slice(-HISTORY_LIMIT));
    projectRef.current = restored;
    setProject(restored);
  }, []);

  const handleSelectClip = useCallback((clipId: string | null) => {
    setSelectedClipId(clipId);
    if (!clipId) return;
    const found = findClip(projectRef.current, clipId);
    if (found) setSelectedTrackId(found.track.id);
  }, []);

  const splitClip = useCallback(
    (clipId: string) => {
      commit(splitClipAt(projectRef.current, clipId, player.timeMs));
    },
    [commit, player.timeMs],
  );

  const copyClip = useCallback(
    (clipId: string) => {
      const found = findClip(projectRef.current, clipId);
      if (!found) {
        notify("error", t("toasts.clipMissing"));
        return;
      }
      setClipboard({ clip: { ...found.clip } });
      notify("info", t("toasts.clipCopied"));
    },
    [notify, t],
  );

  const pasteClip = useCallback(
    (trackId?: string | null) => {
      const target = trackId ?? selectedTrackId;
      if (!target) {
        notify("error", t("toasts.selectTrackFirst"));
        return;
      }
      commit(pasteClipAt(projectRef.current, clipboard, target, player.timeMs, infoById));
    },
    [clipboard, commit, infoById, notify, player.timeMs, selectedTrackId, t],
  );

  const deleteClip = useCallback(
    (clipId: string) => {
      if (!commit(removeClip(projectRef.current, clipId))) return;
      setSelectedClipId((current) => (current === clipId ? null : current));
    },
    [commit],
  );

  const duplicateToNewTrack = useCallback(
    (clipId: string) => {
      commit(duplicateClipToNewTrack(projectRef.current, clipId));
    },
    [commit],
  );

  const toggleClipMute = useCallback(
    (clipId: string) => {
      const found = findClip(projectRef.current, clipId);
      if (!found) return;
      apply(updateClip(projectRef.current, clipId, { muted: !found.clip.muted }));
    },
    [apply],
  );

  const updateClipSettings = useCallback(
    (clipId: string, patch: Partial<{ volume: number; muted: boolean; opacity: number }>) => {
      apply(updateClip(projectRef.current, clipId, patch));
    },
    [apply],
  );

  const trimClip = useCallback(
    (clipId: string, edge: "start" | "end", valueMs: number) => {
      commit(trimClipEdge(projectRef.current, clipId, edge, valueMs, infoById));
    },
    [commit, infoById],
  );

  const toggleTrackMute = useCallback(
    (trackId: string) => {
      const track = findTrack(projectRef.current, trackId);
      if (!track) return;
      apply(updateTrack(projectRef.current, trackId, { muted: !track.muted }));
    },
    [apply],
  );

  const setTrackVolume = useCallback(
    (trackId: string, volume: number) => {
      apply(updateTrack(projectRef.current, trackId, { volume }));
    },
    [apply],
  );

  const addTrackOfKind = useCallback(
    (kind: TrackKind) => {
      commit(addTrack(projectRef.current, kind));
    },
    [commit],
  );

  const removeTrackById = useCallback(
    (trackId: string) => {
      const current = projectRef.current;
      const kind = findTrack(current, trackId)?.kind;
      if (kind && current.tracks.filter((track) => track.kind === kind).length <= 1) {
        notify("error", t("toasts.keepOneTrack"));
        return;
      }
      if (!commit(removeTrack(current, trackId))) return;
      setSelectedTrackId((selected) => (selected === trackId ? null : selected));
      setSelectedClipId(null);
    },
    [commit, notify, t],
  );

  const updateProjectSettingsPatch = useCallback(
    (patch: Partial<Pick<EditProject, "name" | "width" | "height" | "fps">>) => {
      apply(updateProjectSettings(projectRef.current, patch));
    },
    [apply],
  );

  const addFromLibrary = useCallback(
    async (recording: Recording) => {
      setAddingId(recording.id);
      try {
        let info = infoById[recording.id];
        if (!info) {
          info = await api.editorProbeSource(recording.id);
          setInfoById((prev) => ({ ...prev, [recording.id]: info! }));
        }
        commit(
          addClipFromSource(
            projectRef.current,
            { recording, info },
            { trackId: selectedTrackId },
          ),
        );
      } catch (error) {
        notify("error", normalizeError(error).message);
      } finally {
        setAddingId(null);
      }
    },
    [commit, infoById, notify, selectedTrackId],
  );

  const zoom = useCallback((factor: number) => {
    setPxPerMs((current) =>
      Math.min(MAX_PX_PER_MS, Math.max(MIN_PX_PER_MS, Number((current * factor).toFixed(5)))),
    );
  }, []);

  const fit = useCallback(() => {
    const width = timelineWrapRef.current?.clientWidth ?? 0;
    if (width <= 120) return;
    const duration = projectDurationMs(projectRef.current);
    const span = Math.max(1000, duration + 2000);
    setPxPerMs(Math.min(MAX_PX_PER_MS, Math.max(MIN_PX_PER_MS, (width - 160) / span)));
  }, []);

  // Export: release the preview while a replace job is running and refresh dirty state afterwards.
  useEffect(() => {
    setSuspended(Boolean(activeExport && activeExport.saveMode === "replace"));
  }, [activeExport]);

  const activeJob = useMemo(() => {
    if (!activeExport) return null;
    return jobs.find((job) => job.id === activeExport.jobId) ?? activeExport.snapshot;
  }, [activeExport, jobs]);

  useEffect(() => {
    if (!activeExport || !activeJob || !isTerminal(activeJob.status)) return;
    setSuspended(false);
    if (activeJob.status === "succeeded") {
      setBaseline(JSON.stringify(projectRef.current));
      notify("success", activeJob.replaced ? t("toasts.exportReplaced") : t("toasts.exportAdded"));
    } else if (activeJob.status === "failed") {
      notify("error", t("toasts.exportFailed", { message: activeJob.error ?? t("common:unknown.error") }));
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [activeJob?.id, activeJob?.status]);

  const exportRunning = Boolean(activeJob && !isTerminal(activeJob.status));

  const commitProjectName = useCallback(() => {
    const trimmed = nameDraft.trim() || t("page.untitledProject");
    if (trimmed !== projectRef.current.name) {
      apply(updateProjectSettings(projectRef.current, { name: trimmed }));
    }
    setNameDraft(trimmed);
  }, [apply, nameDraft, t]);

  const menuItems = useMemo<ContextMenuItem[]>(() => {
    if (!menu) return [];
    if (menu.clipId) {
      const clipId = menu.clipId;
      const found = findClip(project, clipId);
      const start = found?.clip.timelineStartMs ?? 0;
      const end = found ? start + (found.clip.sourceEndMs - found.clip.sourceStartMs) : 0;
      const inside = player.timeMs > start && player.timeMs < end;
      return [
        { id: "split", label: t("menu.splitAtPlayhead"), hint: "S", disabled: !inside, onSelect: () => splitClip(clipId) },
        { id: "copy", label: t("menu.copyClip"), hint: "Ctrl+C", onSelect: () => copyClip(clipId) },
        { id: "paste", label: t("menu.pasteAtPlayhead"), hint: "Ctrl+V", disabled: !clipboard, onSelect: () => pasteClip() },
        { id: "duplicate", label: t("menu.duplicateToNewTrack"), onSelect: () => duplicateToNewTrack(clipId) },
        {
          id: "mute",
          label: found?.clip.muted ? t("menu.unmuteClip") : t("menu.muteClip"),
          separatorBefore: true,
          onSelect: () => toggleClipMute(clipId),
        },
        { id: "delete", label: t("menu.deleteClip"), hint: "Del", danger: true, onSelect: () => deleteClip(clipId) },
      ];
    }
    const trackId = menu.trackId;
    const items: ContextMenuItem[] = [
      { id: "add-video", label: t("menu.addVideoTrack"), onSelect: () => addTrackOfKind("video") },
      { id: "add-audio", label: t("menu.addAudioTrack"), onSelect: () => addTrackOfKind("audio") },
      {
        id: "paste",
        label: t("menu.pasteAtPlayhead"),
        hint: "Ctrl+V",
        separatorBefore: true,
        disabled: !clipboard,
        onSelect: () => pasteClip(trackId),
      },
    ];
    if (trackId) {
      const track = findTrack(project, trackId);
      const sameKind = project.tracks.filter((item) => item.kind === track?.kind).length;
      items.push({
        id: "remove-track",
        label: t("menu.removeTrack"),
        danger: true,
        separatorBefore: true,
        disabled: sameKind <= 1,
        onSelect: () => removeTrackById(trackId),
      });
    }
    return items;
  }, [
    addTrackOfKind,
    clipboard,
    copyClip,
    deleteClip,
    duplicateToNewTrack,
    menu,
    pasteClip,
    player.timeMs,
    project,
    removeTrackById,
    splitClip,
    t,
    toggleClipMute,
  ]);

  // Keyboard shortcuts (ignored while typing in a form control).
  const actionsRef = useRef({ project, selectedClipId, selectedTrackId, timeMs: player.timeMs, clipboard });
  actionsRef.current = { project, selectedClipId, selectedTrackId, timeMs: player.timeMs, clipboard };
  const handlersRef = useRef({
    undo,
    redo,
    splitClip,
    copyClip,
    pasteClip,
    deleteClip,
    trimClip,
    toggle: player.toggle,
  });
  handlersRef.current = {
    undo,
    redo,
    splitClip,
    copyClip,
    pasteClip,
    deleteClip,
    trimClip,
    toggle: player.toggle,
  };

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (isFormTarget(event.target)) return;
      const { selectedClipId: clipId, timeMs } = actionsRef.current;
      const handlers = handlersRef.current;
      const mod = event.ctrlKey || event.metaKey;

      if (event.key === "Escape" && !mod) {
        setSelectedClipId(null);
        setMenu(null);
        return;
      }
      if (mod && event.key.toLowerCase() === "z") {
        event.preventDefault();
        if (event.shiftKey) handlers.redo();
        else handlers.undo();
        return;
      }
      if (mod && event.key.toLowerCase() === "y") {
        event.preventDefault();
        handlers.redo();
        return;
      }
      if (mod && event.key.toLowerCase() === "c") {
        if (!clipId) return;
        event.preventDefault();
        handlers.copyClip(clipId);
        return;
      }
      if (mod && event.key.toLowerCase() === "v") {
        event.preventDefault();
        handlers.pasteClip();
        return;
      }
      if (mod) return;

      if (event.key === " " || event.code === "Space") {
        event.preventDefault();
        handlers.toggle();
        return;
      }
      if (!clipId) return;
      if (event.key === "Delete" || event.key === "Backspace") {
        event.preventDefault();
        handlers.deleteClip(clipId);
        return;
      }
      if (event.key.toLowerCase() === "s") {
        event.preventDefault();
        handlers.splitClip(clipId);
        return;
      }
      if (event.key.toLowerCase() === "i") {
        event.preventDefault();
        handlers.trimClip(clipId, "start", timeMs);
        return;
      }
      if (event.key.toLowerCase() === "o") {
        event.preventDefault();
        handlers.trimClip(clipId, "end", timeMs);
      }
    };

    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  const goLibrary = useCallback(() => {
    onNavigate("library");
  }, [onNavigate]);

  return (
    <div className="flex min-h-[560px] flex-col gap-3 lg:h-[calc(100vh-56px-var(--titlebar-height))] lg:min-h-0 lg:overflow-hidden">
      <div className="flex flex-wrap items-center gap-2">
        <Button variant="ghost" size="sm" icon={<ArrowLeft size={14} />} onClick={goLibrary}>
          {t("page.backToLibrary")}
        </Button>
        <span className="h-4 w-px bg-white/[0.1]" />
        <input
          value={nameDraft}
          maxLength={80}
          aria-label={t("page.projectName")}
          onChange={(event) => setNameDraft(event.target.value)}
          onBlur={commitProjectName}
          onKeyDown={(event) => {
            if (event.key === "Enter") {
              event.preventDefault();
              event.currentTarget.blur();
            }
          }}
          placeholder={t("page.untitledProject")}
          className="input-base h-8 w-[220px] py-0 text-[12.5px]"
        />
        <span className="font-mono text-[10.5px] text-muted">
          {project.width}×{project.height} · {project.fps}fps
        </span>
        <div className="ml-auto flex items-center gap-1.5">
          <button
            type="button"
            aria-label={t("page.undo")}
            title={t("page.undoTitle")}
            disabled={!past.length}
            onClick={undo}
            className={cx(
              "grid h-8 w-8 place-items-center rounded-lg border border-white/[0.08] bg-white/[0.03] text-paper/70 transition-colors hover:bg-white/[0.07] hover:text-paper disabled:cursor-not-allowed disabled:opacity-35",
            )}
          >
            <Undo2 size={14} />
          </button>
          <button
            type="button"
            aria-label={t("page.redo")}
            title={t("page.redoTitle")}
            disabled={!future.length}
            onClick={redo}
            className="grid h-8 w-8 place-items-center rounded-lg border border-white/[0.08] bg-white/[0.03] text-paper/70 transition-colors hover:bg-white/[0.07] hover:text-paper disabled:cursor-not-allowed disabled:opacity-35"
          >
            <Redo2 size={14} />
          </button>
          <Button
            variant="primary"
            size="sm"
            icon={<Download size={13} />}
            disabled={clipCount === 0 || exportRunning || suspended}
            title={clipCount === 0 ? t("page.exportEmptyTitle") : t("page.exportTitle")}
            onClick={() => setExportOpen(true)}
          >
            {t("page.export")}
          </Button>
        </div>
      </div>

      <div className="grid min-h-0 flex-1 gap-3 lg:grid-cols-[268px_minmax(0,1fr)] lg:grid-rows-[minmax(0,1fr)] xl:grid-cols-[300px_minmax(0,1fr)]">
        <div className="flex min-h-0 flex-col gap-3">
          <div className="min-h-0 flex-1">
            <MediaBin
              library={bootstrap.library}
              mediaBase={bootstrap.mediaBase}
              infoById={infoById}
              addingId={addingId}
              failedThumbs={failedThumbs}
              onThumbError={(id) =>
                setFailedThumbs((prev) => {
                  const next = new Set(prev);
                  next.add(id);
                  return next;
                })
              }
              onAdd={(recording) => void addFromLibrary(recording)}
            />
          </div>
          <div className="min-h-0 flex-1">
            <Inspector
              project={project}
              infoById={infoById}
              recordingsById={recordingsById}
              selectedClipId={selectedClipId}
              selectedTrackId={selectedTrackId}
              timeMs={player.timeMs}
              onUpdateClip={updateClipSettings}
              onTrimClip={trimClip}
              onSplit={splitClip}
              onCopy={copyClip}
              onDuplicateToNewTrack={duplicateToNewTrack}
              onDelete={deleteClip}
              onUpdateTrack={(trackId, patch) => apply(updateTrack(projectRef.current, trackId, patch))}
              onRemoveTrack={removeTrackById}
              onAddTrack={addTrackOfKind}
              onUpdateProject={updateProjectSettingsPatch}
            />
          </div>
        </div>

        <div className="flex min-h-0 flex-col gap-3">
          <PreviewStage
            project={project}
            mediaBase={bootstrap.mediaBase}
            active={player.active}
            timeMs={player.timeMs}
            playing={player.playing}
            durationMs={player.durationMs}
            mediaErrors={player.mediaErrors}
            suspended={suspended}
            registerMedia={player.registerMedia}
            unregisterMedia={player.unregisterMedia}
            onMediaReady={player.onMediaReady}
            onMediaError={player.onMediaError}
            onToggle={player.toggle}
            onSeek={player.seek}
          />
          <div ref={timelineWrapRef} className="min-h-0 flex-1">
            <Timeline
              project={project}
              infoById={infoById}
              recordingsById={recordingsById}
              selectedClipId={selectedClipId}
              selectedTrackId={selectedTrackId}
              timeMs={player.timeMs}
              playing={player.playing}
              pxPerMs={pxPerMs}
              onZoom={zoom}
              onFit={fit}
              onSelectTrack={setSelectedTrackId}
              onSelectClip={handleSelectClip}
              onSeek={player.seek}
              onMoveClip={(clipId, targetTrackId, startMs) =>
                commit(moveClip(projectRef.current, clipId, targetTrackId, startMs, { clamp: true, infoById }))
              }
              onTrimClip={trimClip}
              onClipMenu={(clipId, anchor) => setMenu({ anchor, clipId, trackId: null })}
              onEmptyMenu={(anchor, trackId) => setMenu({ anchor, clipId: null, trackId })}
              onToggleTrackMute={toggleTrackMute}
              onTrackVolume={setTrackVolume}
              onRemoveTrack={removeTrackById}
              onToggleClipMute={toggleClipMute}
              onSplit={splitClip}
              onCopy={copyClip}
              onPaste={() => pasteClip()}
              onDuplicateToNewTrack={duplicateToNewTrack}
              onDelete={deleteClip}
            />
          </div>
        </div>
      </div>

      {clipCount === 0 && (
        <div className="flex items-center justify-center gap-2 rounded-xl border border-white/[0.06] bg-white/[0.02] px-4 py-2 text-[11.5px] text-muted">
          <Scissors size={12} />
          {t("page.emptyHint")}
        </div>
      )}

      {menu && (
        <ContextMenu
          anchor={menu.anchor}
          items={menuItems}
          ariaLabel={menu.clipId ? t("menu.clipActions") : t("menu.trackActions")}
          onClose={() => setMenu(null)}
        />
      )}

      {exportOpen && (
        <ExportDialog
          project={project}
          infoById={infoById}
          recordingsById={recordingsById}
          jobs={jobs}
          onCancelJob={onCancelJob}
          onClose={() => setExportOpen(false)}
          onJobStarted={(job, request: ExportRequest) => {
            setActiveExport({ jobId: job.id, saveMode: request.saveMode, snapshot: job });
          }}
          onPlayRecording={(recordingId) => {
            setExportOpen(false);
            onPlayRecording(recordingId);
          }}
          onReturnToLibrary={() => {
            setExportOpen(false);
            goLibrary();
          }}
        />
      )}
    </div>
  );
}
