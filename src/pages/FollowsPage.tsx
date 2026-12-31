import { useEffect, useMemo, useState } from "react";
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import {
  ChevronDown,
  Clock3,
  Heart,
  Puzzle,
  Radio,
  RefreshCw,
  Search,
  Square,
  Trash2,
  UserRound,
  X,
} from "lucide-react";
import type {
  Bootstrap,
  FollowGroupSetting,
  FollowItem,
  FollowRefreshSummary,
  FollowStatus,
  LoadedPluginView,
  SessionView,
} from "../lib/types";
import { api, normalizeError } from "../lib/ipc";
import { cx, formatDuration, formatRelative, isActiveStatus } from "../lib/format";
import { SessionStatusBadge } from "../components/SessionStatusBadge";
import {
  Badge,
  Button,
  ConfirmDialog,
  EmptyState,
  PageHeader,
  Toggle,
} from "../components/ui";

interface FollowsPageProps {
  bootstrap: Bootstrap;
  onRefresh: () => void;
  notify: (kind: "success" | "error" | "info", message: string) => void;
}

type FollowsTFunction = TFunction<readonly ["follows", "common"]>;
type IntervalPresetKey = "interval.presets.off" | "interval.presets.minutes" | "interval.presets.hours";

const DEFAULT_REFRESH_SECONDS = 1800;
const INTERVAL_PRESETS: Array<{ value: number; labelKey: IntervalPresetKey; count?: number }> = [
  { value: 0, labelKey: "interval.presets.off" },
  { value: 60, labelKey: "interval.presets.minutes", count: 1 },
  { value: 300, labelKey: "interval.presets.minutes", count: 5 },
  { value: 600, labelKey: "interval.presets.minutes", count: 10 },
  { value: 1800, labelKey: "interval.presets.minutes", count: 30 },
  { value: 3600, labelKey: "interval.presets.hours", count: 1 },
  { value: 10800, labelKey: "interval.presets.hours", count: 3 },
  { value: 21600, labelKey: "interval.presets.hours", count: 6 },
  { value: 43200, labelKey: "interval.presets.hours", count: 12 },
  { value: 86400, labelKey: "interval.presets.hours", count: 24 },
];

type StatusFilter = "all" | FollowStatus;
const UNKNOWN_PLUGIN_KEY = "__unknown__";

const STATUS_TABS: Array<{
  key: StatusFilter;
  labelKey: "status.all" | "status.live" | "status.offline" | "status.unknown";
}> = [
  { key: "all", labelKey: "status.all" },
  { key: "live", labelKey: "status.live" },
  { key: "offline", labelKey: "status.offline" },
  { key: "unknown", labelKey: "status.unknown" },
];

interface FollowGroup {
  /** `null` is the unknown-plugin group. */
  pluginId: string | null;
  key: string;
  name: string;
  plugin?: LoadedPluginView;
  items: FollowItem[];
  refreshIntervalSeconds: number;
}

function intervalParts(seconds: number): { unit: "minutes" | "hours" | "days"; count: number } {
  if (seconds < 3600) {
    return { unit: "minutes", count: Math.round(seconds / 60) };
  }
  if (seconds < 86400) {
    const hours = seconds % 3600 === 0 ? seconds / 3600 : Number((seconds / 3600).toFixed(1));
    return { unit: "hours", count: hours };
  }
  const days = seconds % 86400 === 0 ? seconds / 86400 : Number((seconds / 86400).toFixed(1));
  return { unit: "days", count: days };
}

function formatInterval(seconds: number, t: FollowsTFunction): string {
  if (!seconds || seconds <= 0) return t("interval.off");
  const { unit, count } = intervalParts(seconds);
  return t(`interval.${unit}`, { count });
}

function pluginKeyOf(follow: FollowItem): string {
  return follow.pluginId || UNKNOWN_PLUGIN_KEY;
}

function pluginNameOf(follow: FollowItem, plugins: LoadedPluginView[], t: FollowsTFunction): string {
  if (follow.pluginId) {
    const loaded = plugins.find((p) => p.id === follow.pluginId);
    if (loaded) return loaded.name;
  }
  return follow.pluginName || t("plugin.unknown");
}

/**
 * Active session (including finalizing) for a follow. Mirrors the backend's
 * `active_session_view_for_follow` matching rule: follow id or source URL.
 */
function activeSessionForFollow(sessions: SessionView[], follow: FollowItem): SessionView | undefined {
  return sessions.find(
    (s) => isActiveStatus(s.status) && (s.followId === follow.id || s.url === follow.url),
  );
}

export function FollowsPage({ bootstrap, onRefresh, notify }: FollowsPageProps) {
  const { t, i18n } = useTranslation(["follows", "common"]);
  const [statusFilter, setStatusFilter] = useState<StatusFilter>("all");
  const [pluginFilter, setPluginFilter] = useState("all");
  const [query, setQuery] = useState("");
  const [refreshingId, setRefreshingId] = useState<string | null>(null);
  const [startingId, setStartingId] = useState<string | null>(null);
  const [stoppingId, setStoppingId] = useState<string | null>(null);
  const [groupIntervalBusyKey, setGroupIntervalBusyKey] = useState<string | null>(null);
  const [groupRefreshingKey, setGroupRefreshingKey] = useState<string | null>(null);
  const [refreshAllBusy, setRefreshAllBusy] = useState(false);
  const [autoBusyId, setAutoBusyId] = useState<string | null>(null);
  const [removeTarget, setRemoveTarget] = useState<FollowItem | null>(null);
  const [removing, setRemoving] = useState(false);

  const follows = bootstrap.follows;
  const plugins = bootstrap.plugins;
  const sessions = bootstrap.sessions;
  const groupSettings = bootstrap.followGroupSettings;

  const counts = useMemo(
    () => ({
      all: follows.length,
      live: follows.filter((f) => f.status === "live").length,
      offline: follows.filter((f) => f.status === "offline").length,
      unknown: follows.filter((f) => f.status === "unknown").length,
    }),
    [follows],
  );

  const pluginOptions = useMemo(() => {
    const map = new Map<string, { id: string; name: string; count: number }>();
    for (const follow of follows) {
      const id = pluginKeyOf(follow);
      const existing = map.get(id);
      if (existing) {
        existing.count += 1;
      } else {
        map.set(id, { id, name: pluginNameOf(follow, plugins, t), count: 1 });
      }
    }
    return [...map.values()].sort((a, b) => a.name.localeCompare(b.name, i18n.language));
  }, [follows, plugins, t, i18n.language]);

  useEffect(() => {
    if (pluginFilter !== "all" && !pluginOptions.some((opt) => opt.id === pluginFilter)) {
      setPluginFilter("all");
    }
  }, [pluginFilter, pluginOptions]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    return follows.filter((follow) => {
      if (statusFilter !== "all" && follow.status !== statusFilter) return false;
      if (pluginFilter !== "all" && pluginKeyOf(follow) !== pluginFilter) return false;
      if (!q) return true;
      return [follow.title, follow.author ?? "", follow.url].some((text) =>
        text.toLowerCase().includes(q),
      );
    });
  }, [follows, statusFilter, pluginFilter, query]);

  const pluginOrder = useMemo(() => {
    const order = new Map<string, number>();
    pluginOptions.forEach((opt, index) => order.set(opt.id, index));
    return order;
  }, [pluginOptions]);

  const groupIntervalOf = useMemo(() => {
    const map = new Map<string, number>();
    for (const setting of groupSettings) {
      map.set(setting.pluginId ?? UNKNOWN_PLUGIN_KEY, setting.refreshIntervalSeconds);
    }
    return (pluginId: string | null, items: FollowItem[]): number => {
      const stored = map.get(pluginId ?? UNKNOWN_PLUGIN_KEY);
      if (stored !== undefined) return stored;
      return items[0]?.refreshIntervalSeconds ?? DEFAULT_REFRESH_SECONDS;
    };
  }, [groupSettings]);

  const groups = useMemo<FollowGroup[]>(() => {
    const map = new Map<string, FollowGroup>();
    for (const follow of filtered) {
      const id = pluginKeyOf(follow);
      const existing = map.get(id);
      if (existing) {
        existing.items.push(follow);
        continue;
      }
      const plugin = follow.pluginId ? plugins.find((p) => p.id === follow.pluginId) : undefined;
      map.set(id, {
        pluginId: follow.pluginId ?? null,
        key: id,
        name: pluginNameOf(follow, plugins, t),
        plugin,
        items: [follow],
        refreshIntervalSeconds: 0,
      });
    }
    const list = [...map.values()].map((group) => ({
      ...group,
      refreshIntervalSeconds: groupIntervalOf(group.pluginId, group.items),
    }));
    return list.sort((a, b) => {
      const aUnknown = a.key === UNKNOWN_PLUGIN_KEY;
      const bUnknown = b.key === UNKNOWN_PLUGIN_KEY;
      if (aUnknown !== bUnknown) return aUnknown ? 1 : -1;
      return (
        (pluginOrder.get(a.key) ?? Number.MAX_SAFE_INTEGER) -
        (pluginOrder.get(b.key) ?? Number.MAX_SAFE_INTEGER)
      );
    });
  }, [filtered, plugins, t, pluginOrder, groupIntervalOf]);

  const filtersActive = statusFilter !== "all" || pluginFilter !== "all" || query.trim() !== "";

  const clearFilters = () => {
    setStatusFilter("all");
    setPluginFilter("all");
    setQuery("");
  };

  const notifyRefreshSummary = (
    summary: FollowRefreshSummary,
    successKey: "toasts.groupRefreshed" | "toasts.allRefreshed",
    successValues: Record<string, unknown>,
  ) => {
    if (summary.total === 0) return;
    if (summary.refreshed === 0 && summary.skipped > 0) {
      notify("info", t("toasts.refreshBusy"));
      return;
    }
    if (summary.failed > 0) {
      notify(
        "info",
        t("toasts.refreshPartial", {
          ...successValues,
          count: summary.refreshed,
          failed: summary.failed,
        }),
      );
      return;
    }
    notify("success", t(successKey, { ...successValues, count: summary.refreshed }));
  };

  const refreshFollow = async (follow: FollowItem) => {
    setRefreshingId(follow.id);
    try {
      const result = await api.followRefresh(follow.id);
      if (result.warning) {
        notify("info", result.warning);
      } else {
        notify("success", t("toasts.refreshed", { title: result.follow.title }));
      }
      onRefresh();
    } catch (e) {
      notify("error", normalizeError(e).message);
    } finally {
      setRefreshingId(null);
    }
  };

  const refreshGroup = async (group: FollowGroup) => {
    setGroupRefreshingKey(group.key);
    try {
      const summary = await api.followRefreshGroup(group.pluginId);
      notifyRefreshSummary(summary, "toasts.groupRefreshed", { group: group.name });
      onRefresh();
    } catch (e) {
      notify("error", normalizeError(e).message);
    } finally {
      setGroupRefreshingKey(null);
    }
  };

  const refreshAll = async () => {
    setRefreshAllBusy(true);
    try {
      const summary = await api.followRefreshAll();
      notifyRefreshSummary(summary, "toasts.allRefreshed", {});
      onRefresh();
    } catch (e) {
      notify("error", normalizeError(e).message);
    } finally {
      setRefreshAllBusy(false);
    }
  };

  const startRecording = async (follow: FollowItem) => {
    if (startingId !== null) return;
    setStartingId(follow.id);
    try {
      await api.followStartRecording(follow.id);
      notify("success", t("toasts.recordingStarted", { title: follow.title }));
      onRefresh();
    } catch (e) {
      notify("error", normalizeError(e).message);
      onRefresh();
    } finally {
      setStartingId(null);
    }
  };

  const stopSession = async (session: SessionView) => {
    setStoppingId(session.id);
    try {
      await api.stopRecording(session.id);
      notify("info", t("toasts.stopping"));
    } catch (e) {
      notify("error", normalizeError(e).message);
    } finally {
      setStoppingId(null);
    }
  };

  const setGroupInterval = async (group: FollowGroup, seconds: number) => {
    setGroupIntervalBusyKey(group.key);
    try {
      await api.followSetGroupInterval(group.pluginId, seconds);
      if (seconds === 0) {
        notify("success", t("toasts.groupIntervalOff", { group: group.name }));
      } else {
        const { unit, count } = intervalParts(seconds);
        notify(
          "success",
          t(`toasts.groupIntervalSet.${unit}`, { group: group.name, count }),
        );
      }
      onRefresh();
    } catch (e) {
      notify("error", normalizeError(e).message);
    } finally {
      setGroupIntervalBusyKey(null);
    }
  };

  const setAutoRecordFor = async (follow: FollowItem, enabled: boolean) => {
    setAutoBusyId(follow.id);
    try {
      await api.followSetAutoRecord(follow.id, enabled);
      notify(
        "success",
        enabled
          ? t("toasts.autoRecordOn", { title: follow.title })
          : t("toasts.autoRecordOff", { title: follow.title }),
      );
      onRefresh();
    } catch (e) {
      notify("error", normalizeError(e).message);
      onRefresh();
    } finally {
      setAutoBusyId(null);
    }
  };

  const removeFollow = async () => {
    if (!removeTarget) return;
    setRemoving(true);
    try {
      await api.followRemove(removeTarget.id);
      notify("success", t("toasts.unfollowed", { title: removeTarget.title }));
      setRemoveTarget(null);
      onRefresh();
    } catch (e) {
      notify("error", normalizeError(e).message);
    } finally {
      setRemoving(false);
    }
  };

  return (
    <div className="mx-auto max-w-[1320px]">
      <PageHeader
        eyebrow="Watchlist"
        title={t("header.title")}
        description={t("header.description")}
        actions={
          <div className="flex flex-wrap items-center gap-2">
            <Badge tone="outline">{t("counts.follows", { count: follows.length })}</Badge>
            {counts.live > 0 && (
              <Badge tone="rec" dot>
                {t("counts.live", { count: counts.live })}
              </Badge>
            )}
            {follows.length > 0 && (
              <Button
                variant="secondary"
                size="sm"
                loading={refreshAllBusy}
                onClick={refreshAll}
                icon={!refreshAllBusy ? <RefreshCw size={13} /> : undefined}
              >
                {t("header.refreshAll")}
              </Button>
            )}
          </div>
        }
      />

      {follows.length === 0 ? (
        <div className="panel">
          <EmptyState
            icon={<Heart size={26} />}
            title={t("empty.title")}
            description={t("empty.description")}
          />
        </div>
      ) : (
        <>
          <div className="panel p-4">
            <div className="flex flex-col gap-3 lg:flex-row lg:items-center lg:justify-between">
              <div className="flex w-fit flex-wrap items-center gap-1 rounded-xl border border-white/[0.07] bg-black/20 p-1">
                {STATUS_TABS.map((tab) => {
                  const active = statusFilter === tab.key;
                  return (
                    <button
                      key={tab.key}
                      type="button"
                      onClick={() => setStatusFilter(tab.key)}
                      aria-pressed={active}
                      className={cx(
                        "inline-flex items-center gap-1.5 rounded-lg px-3 py-1.5 text-[12px] font-medium transition-colors",
                        active
                          ? "bg-white/[0.09] text-paper shadow-sm"
                          : "text-muted hover:bg-white/[0.04] hover:text-paper/80",
                      )}
                    >
                      {t(tab.labelKey)}
                      <span
                        className={cx(
                          "rounded-md px-1.5 font-mono text-[10px]",
                          active ? "bg-white/[0.08] text-paper/65" : "bg-white/[0.04] text-paper/40",
                        )}
                      >
                        {counts[tab.key]}
                      </span>
                    </button>
                  );
                })}
              </div>
              <div className="flex flex-col gap-2 sm:flex-row sm:items-center">
                <select
                  value={pluginFilter}
                  onChange={(e) => setPluginFilter(e.target.value)}
                  aria-label={t("filters.pluginFilterAria")}
                  className="input-base h-9 min-w-[170px] py-0 text-[12px]"
                >
                  <option value="all">{t("filters.allPlugins", { count: follows.length })}</option>
                  {pluginOptions.map((opt) => (
                    <option key={opt.id} value={opt.id}>
                      {opt.name} ({opt.count})
                    </option>
                  ))}
                </select>
                <div className="relative">
                  <Search
                    size={14}
                    className="pointer-events-none absolute left-3 top-1/2 -translate-y-1/2 text-muted"
                  />
                  <input
                    value={query}
                    onChange={(e) => setQuery(e.target.value)}
                    placeholder={t("filters.searchPlaceholder")}
                    spellCheck={false}
                    className="input-base h-9 w-full pl-9 pr-8 text-[12px] sm:w-[230px]"
                  />
                  {query !== "" && (
                    <button
                      type="button"
                      onClick={() => setQuery("")}
                      aria-label={t("filters.clearSearch")}
                      className="absolute right-2.5 top-1/2 -translate-y-1/2 text-muted transition-colors hover:text-paper"
                    >
                      <X size={12} />
                    </button>
                  )}
                </div>
              </div>
            </div>
            <div className="mt-2.5 flex flex-wrap items-center justify-between gap-2 text-[11px] text-muted">
              <span>
                {t("filters.showing", { shown: filtered.length, count: follows.length })}
              </span>
              {filtersActive && (
                <button
                  type="button"
                  onClick={clearFilters}
                  className="text-paper/55 underline decoration-white/15 underline-offset-2 transition-colors hover:text-paper"
                >
                  {t("filters.clear")}
                </button>
              )}
            </div>
          </div>

          {filtered.length === 0 ? (
            <div className="panel mt-4">
              <EmptyState
                icon={<Search size={26} />}
                title={t("filters.noResultsTitle")}
                description={t("filters.noResultsDescription")}
                action={
                  <Button variant="secondary" size="sm" onClick={clearFilters}>
                    {t("filters.clear")}
                  </Button>
                }
              />
            </div>
          ) : (
            <div className="mt-4 flex flex-col gap-5">
              {groups.map((group) => (
                <section key={group.key}>
                  <div className="mb-2 flex flex-wrap items-center gap-x-2 gap-y-1.5 px-0.5">
                    {group.plugin?.iconDataUrl ? (
                      <img
                        src={group.plugin.iconDataUrl}
                        alt=""
                        className="h-4 w-4 shrink-0 rounded-sm object-cover"
                      />
                    ) : (
                      <Puzzle size={13} className="shrink-0 text-paper/45" />
                    )}
                    <h2
                      className="min-w-0 truncate font-display text-[13px] font-semibold text-paper/85"
                      title={group.plugin?.id ?? group.key}
                    >
                      {group.name}
                    </h2>
                    <span className="shrink-0 rounded-full border border-white/[0.07] bg-white/[0.035] px-2 py-px font-mono text-[10px] text-paper/50">
                      {group.items.length}
                    </span>
                    {group.plugin && !group.plugin.enabled && (
                      <span className="shrink-0 text-[10.5px] text-warn-400/85">
                        {t("common:disabled")}
                      </span>
                    )}
                    <div className="ml-auto flex shrink-0 items-center gap-1.5">
                      <IntervalControl
                        groupName={group.name}
                        seconds={group.refreshIntervalSeconds}
                        busy={groupIntervalBusyKey === group.key}
                        onChange={(seconds) => setGroupInterval(group, seconds)}
                        onInvalid={() => notify("error", t("interval.customRangeError"))}
                      />
                      <Button
                        size="sm"
                        variant="secondary"
                        loading={groupRefreshingKey === group.key}
                        disabled={groupRefreshingKey !== null}
                        onClick={() => refreshGroup(group)}
                        icon={
                          groupRefreshingKey !== group.key ? <RefreshCw size={12} /> : undefined
                        }
                      >
                        {t("group.refresh")}
                      </Button>
                    </div>
                  </div>
                  <div className="grid gap-3 sm:grid-cols-2 xl:grid-cols-3">
                    {group.items.map((follow) => {
                      const session = activeSessionForFollow(sessions, follow);
                      return (
                        <FollowCard
                          key={follow.id}
                          follow={follow}
                          groupName={group.name}
                          session={session}
                          stopping={session !== undefined && stoppingId === session.id}
                          refreshing={refreshingId === follow.id}
                          starting={startingId === follow.id}
                          recordBusy={startingId !== null}
                          autoBusy={autoBusyId === follow.id}
                          onRefresh={refreshFollow}
                          onSetAutoRecord={setAutoRecordFor}
                          onRemove={setRemoveTarget}
                          onRecord={startRecording}
                          onStop={stopSession}
                        />
                      );
                    })}
                  </div>
                </section>
              ))}
            </div>
          )}
        </>
      )}

      <ConfirmDialog
        open={removeTarget !== null}
        title={t("confirmRemove.title")}
        message={t("confirmRemove.message", { title: removeTarget?.title ?? "" })}
        confirmLabel={t("confirmRemove.confirm")}
        danger
        busy={removing}
        onCancel={() => setRemoveTarget(null)}
        onConfirm={removeFollow}
      />
    </div>
  );
}

/** Initial/fallback minute text for the custom interval editor. */
function intervalMinutesInput(seconds: number): string {
  return String(Math.max(1, Math.round((seconds > 0 ? seconds : DEFAULT_REFRESH_SECONDS) / 60)));
}

/**
 * Per-plugin-group refresh interval selector: a pill-styled native select (presets + custom)
 * that swaps to a single-line inline editor for custom minutes so the group header keeps one row.
 */
function IntervalControl({
  groupName,
  seconds,
  busy,
  onChange,
  onInvalid,
}: {
  groupName: string;
  seconds: number;
  busy: boolean;
  onChange: (seconds: number) => void;
  onInvalid: () => void;
}) {
  const { t } = useTranslation(["follows", "common"]);
  const isPreset = INTERVAL_PRESETS.some((p) => p.value === seconds);
  const [customOpen, setCustomOpen] = useState(!isPreset);
  const [customMinutes, setCustomMinutes] = useState(() => intervalMinutesInput(seconds));
  const [customInvalid, setCustomInvalid] = useState(false);

  useEffect(() => {
    setCustomOpen(!INTERVAL_PRESETS.some((p) => p.value === seconds));
    setCustomMinutes(intervalMinutesInput(seconds));
    setCustomInvalid(false);
  }, [seconds]);

  const closeCustom = () => {
    setCustomOpen(false);
    setCustomInvalid(false);
    setCustomMinutes(intervalMinutesInput(seconds));
  };

  const applyCustom = () => {
    const minutes = Number(customMinutes);
    if (!Number.isFinite(minutes) || minutes < 1 || minutes > 10080) {
      setCustomInvalid(true);
      onInvalid();
      return;
    }
    setCustomInvalid(false);
    onChange(Math.round(minutes * 60));
  };

  if (customOpen) {
    return (
      <form
        noValidate
        onSubmit={(event) => {
          event.preventDefault();
          if (!busy) applyCustom();
        }}
        className={cx(
          "flex h-8 items-center gap-1.5 rounded-xl border bg-black/30 pl-2.5 pr-1 transition-[border-color,box-shadow] duration-150 focus-within:shadow-[0_0_0_3px_rgba(255,75,62,0.14)]",
          customInvalid
            ? "border-rec-400/60 focus-within:border-rec-400/70"
            : "border-white/[0.09] focus-within:border-rec-400/60",
        )}
      >
        <Clock3 size={12} className="shrink-0 text-paper/45" aria-hidden="true" />
        <input
          type="number"
          inputMode="numeric"
          min={1}
          max={10080}
          value={customMinutes}
          disabled={busy}
          aria-invalid={customInvalid || undefined}
          onChange={(e) => {
            setCustomMinutes(e.target.value);
            setCustomInvalid(false);
          }}
          className="h-7 w-[44px] shrink-0 appearance-none bg-transparent px-1 text-right font-mono text-[12px] tabular-nums text-paper outline-none [&::-webkit-inner-spin-button]:appearance-none [&::-webkit-outer-spin-button]:appearance-none disabled:opacity-55"
          aria-label={t("interval.customMinutesAria")}
        />
        <span className="shrink-0 text-[11px] text-muted">{t("interval.minutesUnit")}</span>
        <Button type="submit" size="xs" variant="secondary" loading={busy}>
          {t("common:actions.apply")}
        </Button>
        <button
          type="button"
          onClick={closeCustom}
          disabled={busy}
          aria-label={t("common:actions.cancel")}
          title={t("common:actions.cancel")}
          className="grid h-6 w-6 shrink-0 place-items-center rounded-lg text-muted/80 transition-colors hover:bg-white/[0.07] hover:text-paper disabled:opacity-45"
        >
          <X size={12} />
        </button>
      </form>
    );
  }

  return (
    <div className="relative inline-flex h-8 shrink-0 items-center">
      <Clock3
        size={12}
        className="pointer-events-none absolute left-2.5 text-paper/45"
        aria-hidden="true"
      />
      <select
        value={isPreset ? String(seconds) : "custom"}
        disabled={busy}
        onChange={(e) => {
          const value = e.target.value;
          if (value === "custom") {
            setCustomMinutes(intervalMinutesInput(seconds));
            setCustomInvalid(false);
            setCustomOpen(true);
            return;
          }
          onChange(Number(value));
        }}
        className="input-base h-8 w-auto appearance-none py-0 pl-8 pr-7 text-[12px]"
        aria-label={t("group.intervalAria", { group: groupName })}
      >
        {INTERVAL_PRESETS.map((preset) => (
          <option key={preset.value} value={preset.value}>
            {preset.count === undefined
              ? t(preset.labelKey)
              : t(preset.labelKey, { count: preset.count })}
          </option>
        ))}
        <option value="custom">{t("interval.custom")}</option>
      </select>
      <ChevronDown
        size={12}
        className="pointer-events-none absolute right-2.5 text-paper/45"
        aria-hidden="true"
      />
    </div>
  );
}

function FollowCard({
  follow,
  groupName,
  session,
  stopping,
  refreshing,
  starting,
  recordBusy,
  autoBusy,
  onRefresh,
  onSetAutoRecord,
  onRemove,
  onRecord,
  onStop,
}: {
  follow: FollowItem;
  groupName: string;
  session?: SessionView;
  stopping: boolean;
  refreshing: boolean;
  starting: boolean;
  recordBusy: boolean;
  autoBusy: boolean;
  onRefresh: (follow: FollowItem) => void;
  onSetAutoRecord: (follow: FollowItem, enabled: boolean) => void;
  onRemove: (follow: FollowItem) => void;
  onRecord: (follow: FollowItem) => void;
  onStop: (session: SessionView) => void;
}) {
  const { t } = useTranslation(["follows", "common"]);
  const [coverFailed, setCoverFailed] = useState(false);
  const [avatarFailed, setAvatarFailed] = useState(false);

  useEffect(() => {
    setCoverFailed(false);
    setAvatarFailed(false);
  }, [follow.coverUrl, follow.avatarUrl]);

  const avatarSrc =
    follow.avatarUrl && !avatarFailed
      ? follow.avatarUrl
      : follow.coverUrl && !coverFailed
        ? follow.coverUrl
        : null;

  const autoRecordHint =
    follow.refreshIntervalSeconds <= 0 && !follow.autoRecord
      ? t("card.autoRecordNeedsInterval")
      : t("card.autoRecordHint", { group: groupName });
  const recordingSession = session && session.status !== "finalizing" ? session : undefined;
  const finalizingSession = session?.status === "finalizing" ? session : undefined;
  const stopRequested =
    stopping || recordingSession?.finalizeProgress?.phase === "stopping";

  return (
    <article className="panel group flex gap-3 p-3 transition-colors hover:border-white/[0.13]">
      <div className="relative h-8 w-8 shrink-0 overflow-hidden rounded-lg border border-white/[0.08] bg-ink-800">
        {avatarSrc ? (
          <img
            src={avatarSrc}
            alt=""
            loading="lazy"
            className="h-full w-full object-cover"
            onError={() => {
              if (follow.avatarUrl && !avatarFailed) setAvatarFailed(true);
              else setCoverFailed(true);
            }}
          />
        ) : (
          <div className="flex h-full w-full items-center justify-center text-paper/30">
            {follow.status === "live" ? <Radio size={16} /> : <UserRound size={16} />}
          </div>
        )}
        {follow.status === "live" && (
          <span className="absolute bottom-0.5 right-0.5 h-2 w-2 rounded-full border border-ink-850 bg-rec-500" />
        )}
      </div>

      <div className="min-w-0 flex-1">
        <div className="flex items-center justify-between gap-2">
          <h3
            className="truncate font-display text-[13px] font-semibold text-paper"
            title={follow.title}
          >
            {follow.title || t("card.untitled")}
          </h3>
          {session ? <SessionStatusBadge status={session.status} /> : <StatusBadge follow={follow} />}
        </div>
        <div className="mt-0.5 flex min-w-0 items-center gap-1.5 text-[11px] text-muted">
          <span className="max-w-[45%] shrink-0 truncate">
            {follow.author || t("common:unknown.author")}
          </span>
          <span className="shrink-0 text-paper/20">·</span>
          <span
            className="selectable min-w-0 flex-1 truncate font-mono text-[10.5px] text-muted/70"
            title={follow.url}
          >
            {follow.url}
          </span>
        </div>
        {follow.lastError && follow.status !== "live" && (
          <div className="mt-0.5 line-clamp-1 text-[10.5px] text-warn-400/80" title={follow.lastError}>
            {follow.lastError}
          </div>
        )}

        <div className="mt-2 flex flex-col gap-1.5 border-t border-white/[0.055] pt-2">
          <div className="flex items-center justify-between gap-2 text-[10px] text-muted/70">
            <span
              className="inline-flex min-w-0 items-center gap-1 truncate"
              title={formatInterval(follow.refreshIntervalSeconds, t)}
            >
              <Clock3 size={11} className="shrink-0" />
              <span className="truncate">{formatInterval(follow.refreshIntervalSeconds, t)}</span>
            </span>
            <span className="shrink-0">
              {follow.lastCheckedAt
                ? t("card.lastChecked", { time: formatRelative(follow.lastCheckedAt) })
                : t("card.neverChecked")}
            </span>
          </div>

          <div className="flex items-center justify-between gap-2">
            <div className="min-w-0">
              <div className="text-[11px] font-medium text-paper/80">{t("card.autoRecord")}</div>
              <div className="truncate text-[10px] text-muted" title={autoRecordHint}>
                {autoRecordHint}
              </div>
            </div>
            <Toggle
              checked={follow.autoRecord}
              disabled={
                autoBusy ||
                session !== undefined ||
                (!follow.autoRecord && follow.refreshIntervalSeconds <= 0)
              }
              onChange={(next) => onSetAutoRecord(follow, next)}
              label={t("card.autoRecordAria", { title: follow.title })}
            />
          </div>
          {follow.autoRecord && follow.autoRecordSuppressed && (
            <div className="rounded-md border border-warn-400/20 bg-warn-400/[0.06] px-2 py-1 text-[10px] leading-snug text-warn-400">
              {t("card.autoRecordSuppressed")}
            </div>
          )}
        </div>

        <div className="mt-2 flex items-center gap-1.5 border-t border-white/[0.055] pt-2">
          <Button
            size="sm"
            variant="ghost"
            loading={refreshing}
            disabled={refreshing || recordingSession !== undefined}
            onClick={() => onRefresh(follow)}
            icon={!refreshing ? <RefreshCw size={12} /> : undefined}
            className="text-paper/70 hover:text-paper"
          >
            {t("card.refresh")}
          </Button>
          {recordingSession ? (
            <Button
              size="sm"
              variant="outline-danger"
              loading={stopRequested}
              disabled={stopRequested}
              onClick={() => onStop(recordingSession)}
              icon={!stopRequested ? <Square size={11} fill="currentColor" /> : undefined}
            >
              {stopRequested ? t("card.stopping") : t("card.stop")}
            </Button>
          ) : finalizingSession ? (
            <Button size="sm" variant="secondary" loading disabled>
              {t("card.finalizing")}
            </Button>
          ) : (
            <Button
              size="sm"
              variant="secondary"
              loading={starting}
              disabled={refreshing || recordBusy}
              onClick={() => onRecord(follow)}
              icon={!starting ? <Radio size={12} /> : undefined}
            >
              {t("card.record")}
            </Button>
          )}
          {recordingSession && (
            <span className="font-mono text-[10.5px] tabular-nums text-rec-400/90">
              {formatDuration(recordingSession.elapsedMs)}
            </span>
          )}
          <Button
            size="sm"
            variant="ghost"
            disabled={refreshing || session !== undefined}
            onClick={() => onRemove(follow)}
            icon={<Trash2 size={12} />}
            aria-label={t("card.unfollowAria")}
            className="ml-auto text-muted hover:bg-rec-500/10 hover:text-rec-400"
          />
        </div>
      </div>
    </article>
  );
}

function StatusBadge({ follow }: { follow: FollowItem }) {
  const { t } = useTranslation("follows");
  if (follow.status === "live") {
    return (
      <Badge tone="rec" dot>
        {t("status.live")}
      </Badge>
    );
  }
  if (follow.status === "offline") {
    return <Badge tone="outline">{t("status.offline")}</Badge>;
  }
  return (
    <span title={follow.lastError ?? undefined}>
      <Badge tone="warn">{t("status.unknown")}</Badge>
    </span>
  );
}
