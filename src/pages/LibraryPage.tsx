import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  AlertTriangle,
  ArrowLeft,
  CalendarDays,
  ChevronDown,
  Clock3,
  ExternalLink,
  Film,
  FolderOpen,
  HardDrive,
  MoreHorizontal,
  Play,
  Scissors,
  Search,
  Trash2,
  UserRound,
  Video,
  VolumeX,
  X,
  type LucideIcon,
} from "lucide-react";
import type { Bootstrap, EditJobView, Recording } from "../lib/types";
import { api, normalizeError } from "../lib/ipc";
import { cx, formatBytes, formatDateTime, formatDuration, formatLongDuration } from "../lib/format";
import { dateGroupHint, filterRecordings, groupRecordings, type GroupMode } from "../lib/library";
import { isAudioOnlyRecording } from "../lib/editor";
import { Badge, Button, ConfirmDialog, EmptyState, PageHeader } from "../components/ui";
import { VideoPlayer } from "../components/Player";
import { AudioPlayer } from "../components/AudioPlayer";
import { TrimDialog } from "../components/TrimDialog";
import {
  ContextMenu,
  anchorFromElement,
  type ContextMenuItem,
  type MenuAnchor,
} from "../components/ContextMenu";

interface LibraryPageProps {
  bootstrap: Bootstrap;
  jobs: EditJobView[];
  onCancelJob: (id: string) => void;
  onRefresh: () => void;
  onOpenEditor: (sourceIds: string[]) => void;
  initialRecordingId?: string | null;
  notify: (kind: "success" | "error" | "info", message: string) => void;
}

interface MenuState {
  recording: Recording;
  anchor: MenuAnchor;
  fromPlayback: boolean;
}

interface TrimState {
  recording: Recording;
  mode: "trim" | "audio";
}

const PREVIEW_DELAY_MS = 1000;
const GROUP_MODE_STORAGE_KEY = "live-recorder.library.groupMode";

const GROUP_MODE_OPTIONS: Array<{
  key: GroupMode;
  labelKey: "groupBy.author" | "groupBy.date";
  icon: LucideIcon;
}> = [
  { key: "author", labelKey: "groupBy.author", icon: UserRound },
  { key: "date", labelKey: "groupBy.date", icon: CalendarDays },
];

function loadGroupMode(): GroupMode {
  try {
    return window.localStorage.getItem(GROUP_MODE_STORAGE_KEY) === "date" ? "date" : "author";
  } catch {
    return "author";
  }
}

function saveGroupMode(mode: GroupMode) {
  try {
    window.localStorage.setItem(GROUP_MODE_STORAGE_KEY, mode);
  } catch {
    // storage may be unavailable; grouping still works for the session
  }
}

export function LibraryPage({
  bootstrap,
  jobs,
  onCancelJob,
  onRefresh,
  onOpenEditor,
  initialRecordingId,
  notify,
}: LibraryPageProps) {
  const { t } = useTranslation(["library", "common"]);
  const [query, setQuery] = useState("");
  const [groupMode, setGroupModeState] = useState<GroupMode>(loadGroupMode);
  const [collapsed, setCollapsed] = useState<Set<string>>(new Set());
  const [selectedId, setSelectedId] = useState<string | null>(initialRecordingId ?? null);
  const [deleteTarget, setDeleteTarget] = useState<Recording | null>(null);
  const [deleting, setDeleting] = useState(false);
  const [failedThumbs, setFailedThumbs] = useState<Set<string>>(new Set());
  const [failedPreviews, setFailedPreviews] = useState<Set<string>>(new Set());
  const [previewId, setPreviewId] = useState<string | null>(null);
  const [menu, setMenu] = useState<MenuState | null>(null);
  const [trim, setTrim] = useState<TrimState | null>(null);
  const previewTimer = useRef<number | null>(null);

  const setGroupMode = useCallback((mode: GroupMode) => {
    setGroupModeState(mode);
    saveGroupMode(mode);
  }, []);

  const clearPreviewTimer = useCallback(() => {
    if (previewTimer.current !== null) {
      window.clearTimeout(previewTimer.current);
      previewTimer.current = null;
    }
  }, []);

  const cancelPreview = useCallback(() => {
    clearPreviewTimer();
    setPreviewId(null);
  }, [clearPreviewTimer]);

  const schedulePreview = useCallback(
    (id: string) => {
      clearPreviewTimer();
      setPreviewId(null);
      previewTimer.current = window.setTimeout(() => {
        previewTimer.current = null;
        setPreviewId(id);
      }, PREVIEW_DELAY_MS);
    },
    [clearPreviewTimer],
  );

  useEffect(
    () => () => {
      if (previewTimer.current !== null) window.clearTimeout(previewTimer.current);
    },
    [],
  );

  const handlePreviewError = useCallback((id: string) => {
    setFailedPreviews((prev) => {
      if (prev.has(id)) return prev;
      const next = new Set(prev);
      next.add(id);
      return next;
    });
    setPreviewId((prev) => (prev === id ? null : prev));
  }, []);

  const markThumbFailed = useCallback((id: string) => {
    setFailedThumbs((prev) => {
      if (prev.has(id)) return prev;
      const next = new Set(prev);
      next.add(id);
      return next;
    });
  }, []);

  const selected = selectedId ? (bootstrap.library.find((r) => r.id === selectedId) ?? null) : null;

  useEffect(() => {
    if (selectedId !== null && selected === null) setSelectedId(null);
  }, [selectedId, selected]);

  const filtered = useMemo(() => filterRecordings(bootstrap.library, query), [bootstrap.library, query]);
  const groups = useMemo(() => groupRecordings(filtered, groupMode), [filtered, groupMode]);
  const searching = query.trim() !== "";

  const totalSize = bootstrap.library.reduce((sum, r) => sum + r.sizeBytes, 0);
  const totalDuration = bootstrap.library.reduce((sum, r) => sum + r.durationMs, 0);

  const toggleGroup = (key: string) => {
    setCollapsed((prev) => {
      const next = new Set(prev);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  };

  const openPlayback = useCallback(
    (rec: Recording) => {
      clearPreviewTimer();
      setPreviewId(null);
      setSelectedId(rec.id);
    },
    [clearPreviewTimer],
  );

  const closePlayback = useCallback(() => setSelectedId(null), []);

  const revealFile = (rec: Recording) => {
    void api.libraryRevealFile(rec.id).catch((e) => notify("error", normalizeError(e).message));
  };

  const openSystem = (rec: Recording) => {
    void api.libraryOpenFile(rec.id).catch((e) => notify("error", normalizeError(e).message));
  };

  const openMenu = useCallback(
    (recording: Recording, anchor: MenuAnchor, fromPlayback: boolean) => {
      clearPreviewTimer();
      setPreviewId(null);
      setMenu({ recording, anchor, fromPlayback });
    },
    [clearPreviewTimer],
  );

  const fromCard = useCallback(
    (recording: Recording, anchor: MenuAnchor) => openMenu(recording, anchor, false),
    [openMenu],
  );

  const fromPlayback = useCallback(
    (recording: Recording, anchor: MenuAnchor) => openMenu(recording, anchor, true),
    [openMenu],
  );

  const openInEditor = (rec: Recording) => {
    setMenu(null);
    clearPreviewTimer();
    setPreviewId(null);
    onOpenEditor([rec.id]);
  };

  const openTrim = (rec: Recording, mode: "trim" | "audio") => {
    setMenu(null);
    // Release the in-app player before ffmpeg touches the source file (replace mode).
    if (selectedId === rec.id) setSelectedId(null);
    clearPreviewTimer();
    setPreviewId(null);
    setTrim({ recording: rec, mode });
  };

  const remove = async () => {
    if (!deleteTarget) return;
    setDeleting(true);
    try {
      await api.libraryDelete(deleteTarget.id);
      notify("success", t("toasts.deleted"));
      if (selectedId === deleteTarget.id) setSelectedId(null);
      clearPreviewTimer();
      setPreviewId(null);
      setDeleteTarget(null);
      onRefresh();
    } catch (e) {
      notify("error", normalizeError(e).message);
    } finally {
      setDeleting(false);
    }
  };

  const menuItems = useMemo<ContextMenuItem[]>(() => {
    if (!menu) return [];
    const rec = menu.recording;
    const items: ContextMenuItem[] = [];
    if (!menu.fromPlayback) {
      items.push({
        id: "play",
        label: t("menu.play"),
        icon: <Play size={12} />,
        onSelect: () => openPlayback(rec),
      });
    }
    items.push(
      {
        id: "editor",
        label: t("menu.openInEditor"),
        icon: <Scissors size={12} />,
        separatorBefore: !menu.fromPlayback,
        onSelect: () => openInEditor(rec),
      },
      { id: "trim", label: t("menu.trim"), onSelect: () => openTrim(rec, "trim") },
      { id: "audio", label: t("menu.exportAudio"), onSelect: () => openTrim(rec, "audio") },
      {
        id: "system",
        label: t("menu.openSystem"),
        icon: <ExternalLink size={12} />,
        separatorBefore: true,
        onSelect: () => openSystem(rec),
      },
      { id: "reveal", label: t("menu.reveal"), icon: <FolderOpen size={12} />, onSelect: () => revealFile(rec) },
      {
        id: "delete",
        label: t("common:actions.delete"),
        icon: <Trash2 size={12} />,
        danger: true,
        separatorBefore: true,
        onSelect: () => setDeleteTarget(rec),
      },
    );
    return items;
  }, [menu, openPlayback, t]);

  return (
    <div className="mx-auto max-w-[1320px]">
      {selected ? (
        <PlaybackView
          selected={selected}
          library={bootstrap.library}
          mediaBase={bootstrap.mediaBase}
          groupMode={groupMode}
          onGroupModeChange={setGroupMode}
          onBack={closePlayback}
          onSelect={openPlayback}
          onReveal={revealFile}
          onOpenSystem={openSystem}
          onOpenEditor={() => onOpenEditor([selected.id])}
          onMenu={(rec, anchor) => fromPlayback(rec, anchor)}
        />
      ) : (
        <>
          <PageHeader
            eyebrow="Archive"
            title={t("header.title")}
            description={t("header.description")}
            actions={
              <div className="flex items-center gap-2">
                <Button
                  variant="primary"
                  size="sm"
                  icon={<Scissors size={13} />}
                  onClick={() => onOpenEditor([])}
                >
                  {t("header.newProject")}
                </Button>
                <Badge tone="outline">{t("common:counts.files", { count: bootstrap.library.length })}</Badge>
                {bootstrap.library.length > 0 && (
                  <Badge tone="outline">
                    <HardDrive size={11} />
                    {formatBytes(totalSize)}
                  </Badge>
                )}
              </div>
            }
          />

          <div className="mb-5 flex flex-wrap items-center gap-3">
            <div className="relative w-full max-w-sm">
              <Search size={15} className="pointer-events-none absolute left-3.5 top-1/2 -translate-y-1/2 text-muted" />
              <input
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder={t("search.placeholder")}
                spellCheck={false}
                className="input-base h-10 pl-9 pr-9"
              />
              {query !== "" && (
                <button
                  type="button"
                  onClick={() => setQuery("")}
                  aria-label={t("search.clearAria")}
                  className="absolute right-3 top-1/2 -translate-y-1/2 text-muted transition-colors hover:text-paper"
                >
                  <X size={13} />
                </button>
              )}
            </div>

            <div
              className="flex w-fit items-center gap-1 rounded-xl border border-white/[0.07] bg-black/20 p-1"
              role="group"
              aria-label={t("groupBy.aria")}
            >
              {GROUP_MODE_OPTIONS.map((option) => {
                const Icon = option.icon;
                const active = groupMode === option.key;
                return (
                  <button
                    key={option.key}
                    type="button"
                    onClick={() => setGroupMode(option.key)}
                    aria-pressed={active}
                    className={cx(
                      "inline-flex items-center gap-1.5 rounded-lg px-3 py-1.5 text-[12px] font-medium transition-colors",
                      active
                        ? "bg-white/[0.09] text-paper shadow-sm"
                        : "text-muted hover:bg-white/[0.04] hover:text-paper/80",
                    )}
                  >
                    <Icon size={13} />
                    {t(option.labelKey)}
                  </button>
                );
              })}
            </div>

            {query && <span className="text-[11.5px] text-muted">{t("common:counts.results", { count: filtered.length })}</span>}

            <div className="ml-auto hidden items-center gap-4 text-[11.5px] text-muted sm:flex">
              <span className="inline-flex items-center gap-1.5">
                <Clock3 size={12} />
                {t("stats.totalDuration", { duration: formatDuration(totalDuration) })}
              </span>
            </div>
          </div>

          {bootstrap.library.length === 0 ? (
            <div className="panel">
              <EmptyState
                icon={<Film size={26} />}
                title={t("empty.title")}
                description={t("empty.description")}
              />
            </div>
          ) : filtered.length === 0 ? (
            <div className="panel">
              <EmptyState
                icon={<Search size={24} />}
                title={t("noResults.title")}
                description={t("noResults.description", { query })}
                action={
                  <Button variant="secondary" size="sm" onClick={() => setQuery("")}>
                    {t("search.clear")}
                  </Button>
                }
              />
            </div>
          ) : (
            <div className="space-y-7">
              {groups.map((group) => {
                const isCollapsed = !searching && collapsed.has(group.key);
                const hint = groupMode === "date" ? dateGroupHint(group.key) : null;
                return (
                  <section key={group.key} aria-label={group.label}>
                    <div className="mb-3 flex items-center gap-2">
                      <button
                        type="button"
                        onClick={() => toggleGroup(group.key)}
                        disabled={searching}
                        aria-expanded={!isCollapsed}
                        title={searching ? t("group.searchExpandedHint") : isCollapsed ? t("group.expand") : t("group.collapse")}
                        className="-ml-1.5 flex min-w-0 items-center gap-2 rounded-lg px-1.5 py-1 text-left transition-colors hover:bg-white/[0.04] disabled:cursor-default disabled:hover:bg-transparent"
                      >
                        <ChevronDown
                          size={15}
                          className={cx(
                            "shrink-0 text-muted transition-transform duration-150",
                            isCollapsed && "-rotate-90",
                          )}
                        />
                        <span className="grid h-7 w-7 shrink-0 place-items-center rounded-lg border border-white/[0.07] bg-white/[0.03] text-paper/55">
                          {groupMode === "author" ? <UserRound size={13} /> : <CalendarDays size={13} />}
                        </span>
                        <h2 className="truncate font-display text-[14.5px] font-semibold text-paper">
                          {group.label}
                        </h2>
                        {hint && (
                          <span className="shrink-0 rounded-full bg-rec-500/10 px-2 py-0.5 text-[10px] font-medium text-rec-400">
                            {hint}
                          </span>
                        )}
                        <span className="shrink-0 rounded-full border border-white/[0.08] bg-white/[0.03] px-2 py-0.5 font-mono text-[10px] text-muted">
                          {group.items.length}
                        </span>
                      </button>
                      <span className="ml-auto shrink-0 text-[11px] text-muted/75">
                        {formatLongDuration(group.totalDurationMs)}
                      </span>
                    </div>

                    {!isCollapsed && (
                      <div className="grid grid-cols-[repeat(auto-fill,minmax(170px,1fr))] gap-x-3 gap-y-4">
                        {group.items.map((rec) => (
                          <RecordingCard
                            key={rec.id}
                            recording={rec}
                            mediaBase={bootstrap.mediaBase}
                            previewing={previewId === rec.id}
                            previewFailed={failedPreviews.has(rec.id)}
                            thumbFailed={failedThumbs.has(rec.id)}
                            onThumbError={markThumbFailed}
                            onPreviewError={handlePreviewError}
                            onPreviewEnter={schedulePreview}
                            onPreviewLeave={cancelPreview}
                            onOpen={openPlayback}
                            onMenu={fromCard}
                          />
                        ))}
                      </div>
                    )}
                  </section>
                );
              })}
            </div>
          )}
        </>
      )}

      {menu && (
        <ContextMenu
          anchor={menu.anchor}
          items={menuItems}
          ariaLabel={t("menu.aria")}
          onClose={() => setMenu(null)}
        />
      )}

      {trim && (
        <TrimDialog
          recording={trim.recording}
          initialMode={trim.mode}
          mediaBase={bootstrap.mediaBase}
          jobs={jobs}
          onCancelJob={onCancelJob}
          onClose={() => setTrim(null)}
          onExported={() => onRefresh()}
          onPlay={(recordingId) => {
            setTrim(null);
            setSelectedId(recordingId);
          }}
          onShowLibrary={() => {
            setTrim(null);
            setSelectedId(null);
          }}
          notify={notify}
        />
      )}

      <ConfirmDialog
        open={deleteTarget !== null}
        title={t("confirmDelete.title")}
        message={t("confirmDelete.message", {
          title: deleteTarget?.title ?? "",
          size: formatBytes(deleteTarget?.sizeBytes ?? 0),
        })}
        confirmLabel={t("confirmDelete.confirm")}
        danger
        busy={deleting}
        onCancel={() => setDeleteTarget(null)}
        onConfirm={remove}
      />
    </div>
  );
}

function PlaybackView({
  selected,
  library,
  mediaBase,
  groupMode,
  onGroupModeChange,
  onBack,
  onSelect,
  onReveal,
  onOpenSystem,
  onOpenEditor,
  onMenu,
}: {
  selected: Recording;
  library: Recording[];
  mediaBase: string;
  groupMode: GroupMode;
  onGroupModeChange: (mode: GroupMode) => void;
  onBack: () => void;
  onSelect: (rec: Recording) => void;
  onReveal: (rec: Recording) => void;
  onOpenSystem: (rec: Recording) => void;
  onOpenEditor: () => void;
  onMenu: (rec: Recording, anchor: MenuAnchor) => void;
}) {
  const { t } = useTranslation(["library", "common"]);
  const audioOnly = isAudioOnlyRecording(selected);
  const sourceUrl = `${mediaBase}/media/${selected.id}`;

  return (
    <div>
      <div className="mb-4 flex flex-wrap items-center justify-between gap-3">
        <button
          type="button"
          onClick={onBack}
          className="-ml-2 inline-flex items-center gap-1.5 rounded-lg px-2 py-1 text-[12.5px] text-muted transition-colors hover:bg-white/[0.05] hover:text-paper"
        >
          <ArrowLeft size={15} />
          {t("playback.back")}
        </button>
        <div className="flex items-center gap-2">
          <Badge tone="ok">{t("common:actions.saved")}</Badge>
          <Badge tone="outline">{selected.container.toUpperCase()}</Badge>
        </div>
      </div>

      <div className="grid gap-5 xl:grid-cols-[minmax(0,1fr)_320px]">
        <div className="min-w-0 space-y-4">
          {audioOnly ? (
            <AudioPlayer
              key={selected.id}
              sourceUrl={sourceUrl}
              poster={selected.thumbnailUrl}
              title={selected.title}
              autoPlay
            />
          ) : (
            <VideoPlayer
              key={selected.id}
              sourceUrl={sourceUrl}
              kind="vod"
              poster={selected.thumbnailUrl}
              autoPlay
              onOpenSystem={() => onOpenSystem(selected)}
            />
          )}

          <div className="flex flex-wrap items-start justify-between gap-3">
            <div className="min-w-0">
              <h1 className="break-words font-display text-[20px] font-semibold leading-tight tracking-[-0.01em] text-paper">
                {selected.title}
              </h1>
              <div className="mt-1.5 truncate text-[12px] text-muted">
                {selected.author || t("common:unknown.author")} · {selected.pluginName} · {formatDateTime(selected.startedAt)}
              </div>
            </div>
            <div className="flex shrink-0 items-center gap-1.5">
              <Button
                variant="primary"
                size="sm"
                icon={<Scissors size={13} />}
                onClick={onOpenEditor}
              >
                {t("menu.openInEditor")}
              </Button>
              <button
                type="button"
                aria-label={t("playback.moreActions")}
                title={t("playback.moreActions")}
                onClick={(event) => onMenu(selected, anchorFromElement(event.currentTarget))}
                className="grid h-8 w-8 place-items-center rounded-lg border border-white/[0.08] bg-white/[0.03] text-paper/70 transition-colors hover:bg-white/[0.07] hover:text-paper"
              >
                <MoreHorizontal size={16} />
              </button>
            </div>
          </div>

          <div className="grid grid-cols-2 gap-2 sm:grid-cols-4">
            <Meta label={t("meta.duration")} value={formatDuration(selected.durationMs)} />
            <Meta label={t("meta.size")} value={formatBytes(selected.sizeBytes)} />
            <Meta label={t("meta.quality")} value={selected.qualityLabel || "—"} />
            <Meta label={t("meta.container")} value={selected.container.toUpperCase()} />
          </div>

          <div className="rounded-xl border border-white/[0.06] bg-white/[0.025] p-3.5">
            <div className="mb-1 text-[10.5px] uppercase tracking-wider text-muted">{t("meta.source")}</div>
            <div className="selectable break-all font-mono text-[11.5px] text-paper/65">{selected.sourceUrl}</div>
            <div className="mt-2 flex items-center justify-between gap-2 text-[11px] text-muted">
              <span className="truncate" title={selected.outputPath}>
                {selected.outputPath}
              </span>
              <span className="shrink-0">v{selected.pluginVersion}</span>
            </div>
          </div>

          <div className="flex flex-wrap items-center gap-1">
            <Button variant="ghost" size="sm" onClick={() => onReveal(selected)} icon={<FolderOpen size={13} />}>
              {t("menu.reveal")}
            </Button>
            <Button variant="ghost" size="sm" onClick={() => onOpenSystem(selected)} icon={<ExternalLink size={13} />}>
              {t("playback.systemPlayer")}
            </Button>
          </div>
        </div>

        <RecordingSidebar
          library={library}
          selectedId={selected.id}
          groupMode={groupMode}
          onGroupModeChange={onGroupModeChange}
          onSelect={onSelect}
          onMenu={onMenu}
        />
      </div>
    </div>
  );
}

function RecordingSidebar({
  library,
  selectedId,
  groupMode,
  onGroupModeChange,
  onSelect,
  onMenu,
}: {
  library: Recording[];
  selectedId: string;
  groupMode: GroupMode;
  onGroupModeChange: (mode: GroupMode) => void;
  onSelect: (rec: Recording) => void;
  onMenu: (rec: Recording, anchor: MenuAnchor) => void;
}) {
  const { t } = useTranslation(["library", "common"]);
  const [query, setQuery] = useState("");
  const listRef = useRef<HTMLDivElement | null>(null);
  const filtered = useMemo(() => filterRecordings(library, query), [library, query]);
  const groups = useMemo(() => groupRecordings(filtered, groupMode), [filtered, groupMode]);

  useEffect(() => {
    const container = listRef.current;
    if (!container) return;
    const current = container.querySelector<HTMLElement>('[data-current="true"]');
    if (!current) return;
    const containerRect = container.getBoundingClientRect();
    const currentRect = current.getBoundingClientRect();
    if (currentRect.top < containerRect.top) {
      container.scrollTop -= containerRect.top - currentRect.top + 8;
    } else if (currentRect.bottom > containerRect.bottom) {
      container.scrollTop += currentRect.bottom - containerRect.bottom + 8;
    }
  }, [selectedId, groupMode, query, groups]);

  return (
    <aside className="min-w-0 self-start xl:sticky xl:top-0">
      <div className="panel flex max-h-[calc(100vh-56px-var(--titlebar-height))] flex-col overflow-hidden">
        <div className="border-b border-white/[0.06] p-3.5">
          <div className="flex items-center justify-between gap-2">
            <div className="text-[12px] font-semibold text-paper">{t("sidebar.allRecordings")}</div>
            <span className="font-mono text-[10px] text-muted">{t("sidebar.count", { count: library.length })}</span>
          </div>

          <div
            className="mt-2.5 grid grid-cols-2 gap-1 rounded-lg border border-white/[0.07] bg-black/20 p-0.5"
            role="group"
            aria-label={t("sidebar.groupAria")}
          >
            {GROUP_MODE_OPTIONS.map((option) => {
              const active = groupMode === option.key;
              return (
                <button
                  key={option.key}
                  type="button"
                  onClick={() => onGroupModeChange(option.key)}
                  aria-pressed={active}
                  className={cx(
                    "rounded-md px-2 py-1 text-[11px] font-medium transition-colors",
                    active ? "bg-white/[0.09] text-paper shadow-sm" : "text-muted hover:text-paper/80",
                  )}
                >
                  {t(option.labelKey)}
                </button>
              );
            })}
          </div>

          <div className="relative mt-2">
            <Search
              size={12}
              className="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2 text-muted"
            />
            <input
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder={t("sidebar.searchPlaceholder")}
              spellCheck={false}
              className="input-base h-8 py-0 pl-7 pr-7 text-[11.5px]"
            />
            {query !== "" && (
              <button
                type="button"
                onClick={() => setQuery("")}
                aria-label={t("search.clearAria")}
                className="absolute right-2 top-1/2 -translate-y-1/2 text-muted transition-colors hover:text-paper"
              >
                <X size={11} />
              </button>
            )}
          </div>
        </div>

        <div ref={listRef} className="thin-scroll min-h-0 flex-1 overflow-y-auto p-2">
          {groups.length === 0 ? (
            <div className="px-3 py-8 text-center text-[11.5px] text-muted">{t("noResults.title")}</div>
          ) : (
            <div className="space-y-3">
              {groups.map((group) => (
                <div key={group.key} data-group-label={group.label}>
                  <div className="flex items-center justify-between gap-2 px-2 py-1">
                    <span
                      className="truncate text-[10.5px] font-medium tracking-wide text-muted/80"
                      title={group.label}
                    >
                      {group.label}
                    </span>
                    <span className="shrink-0 font-mono text-[9.5px] text-muted/55">{group.items.length}</span>
                  </div>
                  <div className="space-y-0.5">
                    {group.items.map((rec) => {
                      const current = rec.id === selectedId;
                      return (
                        <button
                          key={rec.id}
                          type="button"
                          data-recording-id={rec.id}
                          data-current={current ? "true" : undefined}
                          aria-current={current ? "true" : undefined}
                          onClick={() => onSelect(rec)}
                          onContextMenu={(event) => {
                            event.preventDefault();
                            onMenu(rec, { x: event.clientX, y: event.clientY });
                          }}
                          className={cx(
                            "flex w-full items-center gap-2.5 rounded-lg border p-1.5 text-left transition-colors",
                            current
                              ? "border-rec-500/35 bg-rec-500/[0.1]"
                              : "border-transparent hover:bg-white/[0.045]",
                          )}
                        >
                          <div className="relative aspect-video w-[64px] shrink-0 overflow-hidden rounded-md bg-ink-800">
                            <div className="grid h-full w-full place-items-center text-paper/25">
                              <Video size={14} />
                            </div>
                            {rec.thumbnailUrl && (
                              <img
                                src={rec.thumbnailUrl}
                                alt=""
                                loading="lazy"
                                className="absolute inset-0 h-full w-full object-cover"
                                onError={(e) => {
                                  e.currentTarget.style.display = "none";
                                }}
                              />
                            )}
                            <span className="pointer-events-none absolute bottom-0.5 right-0.5 rounded bg-black/65 px-1 font-mono text-[8.5px] text-white/85">
                              {formatDuration(rec.durationMs)}
                            </span>
                          </div>
                          <div className="min-w-0 flex-1">
                            <div
                              className={cx(
                                "truncate text-[12px] font-medium",
                                current ? "text-rec-400" : "text-paper/85",
                              )}
                              title={rec.title}
                            >
                              {rec.title}
                            </div>
                            <div className="mt-0.5 truncate text-[10px] text-muted/80">
                              {rec.author || t("common:unknown.author")} · {formatDateTime(rec.startedAt)}
                            </div>
                          </div>
                          {current && <Play size={12} className="shrink-0 text-rec-400" fill="currentColor" />}
                        </button>
                      );
                    })}
                  </div>
                </div>
              ))}
            </div>
          )}
        </div>
      </div>
    </aside>
  );
}

function RecordingCard({
  recording,
  mediaBase,
  previewing,
  previewFailed,
  thumbFailed,
  onThumbError,
  onPreviewError,
  onPreviewEnter,
  onPreviewLeave,
  onOpen,
  onMenu,
}: {
  recording: Recording;
  mediaBase: string;
  previewing: boolean;
  previewFailed: boolean;
  thumbFailed: boolean;
  onThumbError: (id: string) => void;
  onPreviewError: (id: string) => void;
  onPreviewEnter: (id: string) => void;
  onPreviewLeave: () => void;
  onOpen: (rec: Recording) => void;
  onMenu: (rec: Recording, anchor: MenuAnchor) => void;
}) {
  const { t } = useTranslation(["library", "common"]);
  const showPreview = previewing && !previewFailed;
  const showThumb = Boolean(recording.thumbnailUrl) && !thumbFailed;

  return (
    <article
      className="group relative min-w-0"
      data-recording-id={recording.id}
      onMouseEnter={() => {
        if (!previewFailed) onPreviewEnter(recording.id);
      }}
      onMouseLeave={onPreviewLeave}
      onContextMenu={(event) => {
        event.preventDefault();
        event.stopPropagation();
        onMenu(recording, { x: event.clientX, y: event.clientY });
      }}
    >
      <button
        type="button"
        onClick={() => onOpen(recording)}
        className="block w-full text-left"
        aria-label={t("card.playAria", { title: recording.title })}
      >
        <div className="relative aspect-video w-full overflow-hidden rounded-xl border border-white/[0.07] bg-ink-800 transition-colors duration-200 group-hover:border-white/[0.16]">
          {showThumb ? (
            <img
              src={recording.thumbnailUrl ?? undefined}
              alt=""
              loading="lazy"
              className="h-full w-full object-cover transition-transform duration-500 group-hover:scale-[1.03]"
              onError={() => onThumbError(recording.id)}
            />
          ) : (
            <div className="flex h-full w-full flex-col items-center justify-center gap-1.5 bg-[radial-gradient(ellipse_at_center,rgba(255,75,62,0.08),transparent_65%)] text-paper/25">
              <Video size={22} />
              <span className="font-mono text-[9px] uppercase tracking-widest text-paper/25">
                {recording.container}
              </span>
            </div>
          )}

          {showPreview && (
            <PreviewVideo recording={recording} mediaBase={mediaBase} onError={() => onPreviewError(recording.id)} />
          )}

          <div className="pointer-events-none absolute inset-0 bg-gradient-to-t from-black/65 via-transparent to-transparent" />

          <div className="pointer-events-none absolute bottom-1.5 left-1.5 flex items-center gap-1">
            <span className="rounded bg-black/65 px-1.5 py-0.5 font-mono text-[9.5px] text-white/90 backdrop-blur">
              {formatDuration(recording.durationMs)}
            </span>
            <span className="rounded bg-black/65 px-1.5 py-0.5 font-mono text-[9.5px] uppercase text-white/75 backdrop-blur">
              {recording.container}
            </span>
          </div>

          {showPreview ? (
            <div className="pointer-events-none absolute left-1.5 top-1.5 inline-flex items-center gap-1 rounded bg-black/65 px-1.5 py-0.5 text-[9.5px] text-white/85 backdrop-blur">
              <VolumeX size={10} />
              {t("card.mutedPreview")}
            </div>
          ) : (
            <div className="pointer-events-none absolute inset-0 grid place-items-center opacity-0 transition-opacity duration-200 group-hover:opacity-100">
              <span className="grid h-9 w-9 place-items-center rounded-full bg-black/60 text-white shadow-lg backdrop-blur transition-transform group-hover:scale-105">
                <Play size={15} className="ml-0.5" fill="currentColor" />
              </span>
            </div>
          )}
        </div>

        <div className="mt-2 px-0.5">
          <div
            className="truncate text-[12.5px] font-medium leading-snug text-paper transition-colors group-hover:text-rec-400"
            title={recording.title}
          >
            {recording.title}
          </div>
          <div className="mt-0.5 flex items-center gap-1.5 truncate text-[10.5px] leading-4 text-muted/85">
            <span className="truncate">{formatDateTime(recording.startedAt)}</span>
            <span className="shrink-0 text-muted/40">·</span>
            <span className="shrink-0 font-mono">{formatBytes(recording.sizeBytes)}</span>
          </div>
          {(recording.skippedSegments ?? 0) > 0 && (
            <div className="mt-1 inline-flex max-w-full items-center gap-1 text-[10.5px] leading-4 text-warn-400/90">
              <AlertTriangle size={11} className="shrink-0" />
              <span className="truncate">
                {t("card.sourceGap", { count: recording.skippedSegments })}
              </span>
            </div>
          )}
        </div>
      </button>

      <div className="pointer-events-none absolute right-1.5 top-1.5 z-10 flex items-center gap-1 opacity-0 transition-opacity duration-150 focus-within:pointer-events-auto focus-within:opacity-100 group-hover:pointer-events-auto group-hover:opacity-100">
        <button
          type="button"
          aria-label={t("card.moreActions")}
          title={t("card.moreActions")}
          onClick={(event) => {
            event.stopPropagation();
            onMenu(recording, anchorFromElement(event.currentTarget));
          }}
          className="grid h-6 w-6 place-items-center rounded-md border border-white/10 bg-black/65 text-white/80 backdrop-blur transition-colors hover:bg-black/85 hover:text-white"
        >
          <MoreHorizontal size={13} />
        </button>
      </div>
    </article>
  );
}

function PreviewVideo({
  recording,
  mediaBase,
  onError,
}: {
  recording: Recording;
  mediaBase: string;
  onError: () => void;
}) {
  const videoRef = useRef<HTMLVideoElement | null>(null);

  useEffect(() => {
    const video = videoRef.current;
    if (!video) return;
    video.muted = true;
    video.playbackRate = 2;
    let cancelled = false;

    const start = () => {
      if (cancelled) return;
      // Re-apply in case the media load reset the playback rate.
      video.playbackRate = 2;
      try {
        const duration = video.duration;
        if (Number.isFinite(duration) && duration > 5) {
          video.currentTime = duration * 0.1;
        }
      } catch {
        // seeking is best-effort
      }
      const attempt = video.play();
      if (attempt) attempt.catch(() => {});
    };

    if (video.readyState >= 1) start();
    else video.addEventListener("loadedmetadata", start, { once: true });

    return () => {
      cancelled = true;
      video.removeEventListener("loadedmetadata", start);
      try {
        video.pause();
      } catch {
        // ignore teardown failures
      }
    };
  }, [recording.id, mediaBase]);

  return (
    <video
      ref={videoRef}
      src={`${mediaBase}/media/${recording.id}`}
      muted
      loop
      playsInline
      preload="auto"
      onError={onError}
      className="pointer-events-none absolute inset-0 h-full w-full object-cover"
    />
  );
}

function Meta({ label, value }: { label: string; value: string }) {
  return (
    <div className="rounded-xl border border-white/[0.06] bg-white/[0.025] px-3 py-2.5">
      <div className="text-[10px] uppercase tracking-wider text-muted">{label}</div>
      <div className="mt-0.5 truncate font-mono text-[12.5px] text-paper/85">{value}</div>
    </div>
  );
}
