import { useEffect, useMemo, useState } from "react";
import {
  Clock3,
  Heart,
  ImageOff,
  Puzzle,
  Radio,
  RefreshCw,
  Search,
  Trash2,
  UserRound,
  X,
} from "lucide-react";
import type { Bootstrap, FollowItem, FollowStatus, LoadedPluginView } from "../lib/types";
import { api, normalizeError } from "../lib/ipc";
import { cx, formatRelative } from "../lib/format";
import {
  Badge,
  Button,
  ConfirmDialog,
  EmptyState,
  PageHeader,
} from "../components/ui";

interface FollowsPageProps {
  bootstrap: Bootstrap;
  onRefresh: () => void;
  notify: (kind: "success" | "error" | "info", message: string) => void;
  onRecordUrl: (url: string) => void;
}

const INTERVAL_PRESETS: Array<{ value: number; label: string }> = [
  { value: 0, label: "关闭" },
  { value: 60, label: "每 1 分钟" },
  { value: 300, label: "每 5 分钟" },
  { value: 600, label: "每 10 分钟" },
  { value: 1800, label: "每 30 分钟" },
  { value: 3600, label: "每 1 小时" },
  { value: 10800, label: "每 3 小时" },
  { value: 21600, label: "每 6 小时" },
  { value: 43200, label: "每 12 小时" },
  { value: 86400, label: "每 24 小时" },
];

type StatusFilter = "all" | FollowStatus;
const UNKNOWN_PLUGIN_KEY = "__unknown__";

const STATUS_TABS: Array<{ key: StatusFilter; label: string }> = [
  { key: "all", label: "全部" },
  { key: "live", label: "直播中" },
  { key: "offline", label: "未开播" },
  { key: "unknown", label: "未知" },
];

function formatInterval(seconds: number): string {
  if (!seconds || seconds <= 0) return "定时刷新已关闭";
  if (seconds < 3600) {
    const minutes = Math.round(seconds / 60);
    return `每 ${minutes} 分钟刷新`;
  }
  if (seconds < 86400) {
    if (seconds % 3600 === 0) return `每 ${seconds / 3600} 小时刷新`;
    return `每 ${(seconds / 3600).toFixed(1)} 小时刷新`;
  }
  if (seconds % 86400 === 0) return `每 ${seconds / 86400} 天刷新`;
  return `每 ${(seconds / 86400).toFixed(1)} 天刷新`;
}

function pluginKeyOf(follow: FollowItem): string {
  return follow.pluginId || UNKNOWN_PLUGIN_KEY;
}

function pluginNameOf(follow: FollowItem, plugins: LoadedPluginView[]): string {
  if (follow.pluginId) {
    const loaded = plugins.find((p) => p.id === follow.pluginId);
    if (loaded) return loaded.name;
  }
  return follow.pluginName || "未识别插件";
}

export function FollowsPage({ bootstrap, onRefresh, notify, onRecordUrl }: FollowsPageProps) {
  const [statusFilter, setStatusFilter] = useState<StatusFilter>("all");
  const [pluginFilter, setPluginFilter] = useState("all");
  const [query, setQuery] = useState("");
  const [refreshingId, setRefreshingId] = useState<string | null>(null);
  const [intervalBusyId, setIntervalBusyId] = useState<string | null>(null);
  const [removeTarget, setRemoveTarget] = useState<FollowItem | null>(null);
  const [removing, setRemoving] = useState(false);

  const follows = bootstrap.follows;
  const plugins = bootstrap.plugins;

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
        map.set(id, { id, name: pluginNameOf(follow, plugins), count: 1 });
      }
    }
    return [...map.values()].sort((a, b) => a.name.localeCompare(b.name, "zh-CN"));
  }, [follows, plugins]);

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

  const filtersActive = statusFilter !== "all" || pluginFilter !== "all" || query.trim() !== "";

  const clearFilters = () => {
    setStatusFilter("all");
    setPluginFilter("all");
    setQuery("");
  };

  const refreshFollow = async (follow: FollowItem) => {
    setRefreshingId(follow.id);
    try {
      const result = await api.followRefresh(follow.id);
      if (result.warning) {
        notify("info", result.warning);
      } else {
        notify("success", `已刷新「${result.follow.title}」`);
      }
      onRefresh();
    } catch (e) {
      notify("error", normalizeError(e).message);
    } finally {
      setRefreshingId(null);
    }
  };

  const setIntervalFor = async (follow: FollowItem, seconds: number) => {
    setIntervalBusyId(follow.id);
    try {
      await api.followSetInterval(follow.id, seconds);
      notify("success", seconds === 0 ? "已关闭定时刷新" : `已设置${formatInterval(seconds)}`);
      onRefresh();
    } catch (e) {
      notify("error", normalizeError(e).message);
    } finally {
      setIntervalBusyId(null);
    }
  };

  const removeFollow = async () => {
    if (!removeTarget) return;
    setRemoving(true);
    try {
      await api.followRemove(removeTarget.id);
      notify("success", `已取消关注「${removeTarget.title}」`);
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
        title="关注"
        description="保存在本机的关注频道。封面缓存在本地（24 小时刷新），开播状态按每项设置的间隔在后台刷新；在录制页解析链接后可添加到关注。"
        actions={
          <div className="flex items-center gap-2">
            <Badge tone="outline">{follows.length} 个关注</Badge>
            {counts.live > 0 && (
              <Badge tone="rec" dot>
                {counts.live} 个直播中
              </Badge>
            )}
          </div>
        }
      />

      {follows.length === 0 ? (
        <div className="panel">
          <EmptyState
            icon={<Heart size={26} />}
            title="还没有关注的主播"
            description="在「录制」页粘贴直播链接并解析，点击结果卡片上的「关注」即可添加；主播未开播时，可在解析失败提示中点击「仍然关注」。关注链接保存在本机，封面会下载缓存，开播状态可按每项设置的间隔定时刷新。"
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
                      {tab.label}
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
                  aria-label="按插件筛选"
                  className="input-base h-9 min-w-[170px] py-0 text-[12px]"
                >
                  <option value="all">全部插件 ({follows.length})</option>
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
                    placeholder="搜索标题、作者或链接"
                    spellCheck={false}
                    className="input-base h-9 w-full pl-9 pr-8 text-[12px] sm:w-[230px]"
                  />
                  {query !== "" && (
                    <button
                      type="button"
                      onClick={() => setQuery("")}
                      aria-label="清除搜索"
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
                显示 {filtered.length} / 共 {follows.length} 个关注
              </span>
              {filtersActive && (
                <button
                  type="button"
                  onClick={clearFilters}
                  className="text-paper/55 underline decoration-white/15 underline-offset-2 transition-colors hover:text-paper"
                >
                  清除筛选
                </button>
              )}
            </div>
          </div>

          {filtered.length === 0 ? (
            <div className="panel mt-4">
              <EmptyState
                icon={<Search size={26} />}
                title="没有符合条件的关注"
                description="当前的状态、插件或关键词筛选没有匹配项，可以清除筛选查看全部关注。"
                action={
                  <Button variant="secondary" size="sm" onClick={clearFilters}>
                    清除筛选
                  </Button>
                }
              />
            </div>
          ) : (
            <div className="mt-4 grid gap-4 sm:grid-cols-2 xl:grid-cols-3">
              {filtered.map((follow) => (
                <FollowCard
                  key={follow.id}
                  follow={follow}
                  plugins={plugins}
                  refreshing={refreshingId === follow.id}
                  intervalBusy={intervalBusyId === follow.id}
                  onRefresh={refreshFollow}
                  onSetInterval={setIntervalFor}
                  onRemove={setRemoveTarget}
                  onRecord={onRecordUrl}
                  notify={notify}
                />
              ))}
            </div>
          )}
        </>
      )}

      <ConfirmDialog
        open={removeTarget !== null}
        title="取消关注？"
        message={
          <span>
            将把「{removeTarget?.title}」从关注列表移除，并删除本地缓存的封面；已录制的视频不受影响。
          </span>
        }
        confirmLabel="取消关注"
        danger
        busy={removing}
        onCancel={() => setRemoveTarget(null)}
        onConfirm={removeFollow}
      />
    </div>
  );
}

function FollowCard({
  follow,
  plugins,
  refreshing,
  intervalBusy,
  onRefresh,
  onSetInterval,
  onRemove,
  onRecord,
  notify,
}: {
  follow: FollowItem;
  plugins: LoadedPluginView[];
  refreshing: boolean;
  intervalBusy: boolean;
  onRefresh: (follow: FollowItem) => void;
  onSetInterval: (follow: FollowItem, seconds: number) => void;
  onRemove: (follow: FollowItem) => void;
  onRecord: (url: string) => void;
  notify: (kind: "success" | "error" | "info", message: string) => void;
}) {
  const [coverFailed, setCoverFailed] = useState(false);
  const [avatarFailed, setAvatarFailed] = useState(false);
  const isPreset = INTERVAL_PRESETS.some((p) => p.value === follow.refreshIntervalSeconds);
  const [customOpen, setCustomOpen] = useState(!isPreset);
  const [customMinutes, setCustomMinutes] = useState(() =>
    String(Math.max(1, Math.round((follow.refreshIntervalSeconds > 0 ? follow.refreshIntervalSeconds : 1800) / 60))),
  );
  const loadedPlugin = follow.pluginId
    ? plugins.find((p) => p.id === follow.pluginId)
    : undefined;
  const pluginLabel = loadedPlugin?.name || follow.pluginName || "未识别插件";

  useEffect(() => {
    setCoverFailed(false);
    setAvatarFailed(false);
  }, [follow.coverUrl, follow.avatarUrl]);

  useEffect(() => {
    setCustomOpen(!INTERVAL_PRESETS.some((p) => p.value === follow.refreshIntervalSeconds));
  }, [follow.refreshIntervalSeconds]);

  const coverSrc =
    follow.coverUrl && !coverFailed
      ? follow.coverUrl
      : follow.avatarUrl && !avatarFailed
        ? follow.avatarUrl
        : null;

  const applyCustom = () => {
    const minutes = Number(customMinutes);
    if (!Number.isFinite(minutes) || minutes < 1 || minutes > 10080) {
      notify("error", "自定义刷新间隔需在 1 分钟到 7 天（10080 分钟）之间");
      return;
    }
    onSetInterval(follow, Math.round(minutes * 60));
  };

  const selectValue = customOpen || !isPreset ? "custom" : String(follow.refreshIntervalSeconds);

  return (
    <article className="panel group flex flex-col overflow-hidden transition-colors hover:border-white/[0.13]">
      <div className="relative aspect-[16/10] w-full overflow-hidden bg-ink-800">
        {coverSrc ? (
          <img
            src={coverSrc}
            alt=""
            loading="lazy"
            className="h-full w-full object-cover transition-transform duration-500 group-hover:scale-[1.03]"
            onError={() => {
              if (follow.coverUrl && !coverFailed) setCoverFailed(true);
              else setAvatarFailed(true);
            }}
          />
        ) : (
          <div className="flex h-full w-full flex-col items-center justify-center gap-2 bg-[radial-gradient(ellipse_at_center,rgba(255,75,62,0.08),transparent_65%)] text-paper/25">
            {follow.status === "live" ? <Radio size={30} /> : <UserRound size={30} />}
            <span className="max-w-[80%] truncate font-mono text-[10px] uppercase tracking-widest text-paper/25">
              {pluginLabel}
            </span>
          </div>
        )}
        <div className="absolute inset-0 bg-gradient-to-t from-black/60 via-transparent to-black/20" />
        <div className="absolute left-2.5 top-2.5">
          <StatusBadge follow={follow} />
        </div>
        {!coverSrc && (
          <div className="absolute right-2.5 top-2.5 rounded-lg bg-black/45 p-1.5 text-white/50 backdrop-blur">
            <ImageOff size={13} />
          </div>
        )}
      </div>

      <div className="flex flex-1 flex-col p-4">
        <div className="flex items-start justify-between gap-2">
          <div className="min-w-0">
            <h3
              className="truncate font-display text-[15px] font-semibold text-paper"
              title={follow.title}
            >
              {follow.title || "未命名主播"}
            </h3>
            <div className="mt-0.5 truncate text-[11.5px] text-muted">
              {follow.author || "未知主播"}
            </div>
            <div className="mt-1.5 flex flex-wrap items-center gap-1.5">
              <span
                title={follow.pluginId ? `插件 ID：${follow.pluginId}` : "该关注项未记录插件信息"}
                className={cx(
                  "inline-flex max-w-full items-center gap-1.5 rounded-full border px-2 py-0.5 text-[10.5px] font-medium",
                  loadedPlugin
                    ? "border-violet-400/20 bg-violet-400/[0.08] text-violet-400"
                    : "border-white/[0.08] bg-white/[0.035] text-paper/50",
                )}
              >
                {loadedPlugin?.iconDataUrl ? (
                  <img
                    src={loadedPlugin.iconDataUrl}
                    alt=""
                    className="h-3.5 w-3.5 shrink-0 rounded-sm object-cover"
                  />
                ) : (
                  <Puzzle size={11} className="shrink-0" />
                )}
                <span className="truncate">{pluginLabel}</span>
                {loadedPlugin && !loadedPlugin.enabled && (
                  <span className="shrink-0 text-warn-400/85">已停用</span>
                )}
              </span>
            </div>
          </div>
        </div>
        <div
          className="selectable mt-2 truncate font-mono text-[10.5px] text-muted/70"
          title={follow.url}
        >
          {follow.url}
        </div>
        {follow.lastError && follow.status !== "live" && (
          <div className="mt-1 line-clamp-1 text-[10.5px] text-warn-400/80" title={follow.lastError}>
            {follow.lastError}
          </div>
        )}

        <div className="mt-3 rounded-xl border border-white/[0.055] bg-black/15 p-3">
          <div className="flex items-center justify-between gap-2">
            <span className="inline-flex items-center gap-1.5 text-[11px] text-muted">
              <Clock3 size={12} />
              {formatInterval(follow.refreshIntervalSeconds)}
            </span>
            <span className="text-[10.5px] text-muted/70">
              {follow.lastCheckedAt ? `上次检查 ${formatRelative(follow.lastCheckedAt)}` : "尚未检查"}
            </span>
          </div>
          <div className="mt-2 flex flex-wrap items-center gap-2">
            <select
              value={selectValue}
              disabled={intervalBusy}
              onChange={(e) => {
                const value = e.target.value;
                if (value === "custom") {
                  if (follow.refreshIntervalSeconds > 0) {
                    setCustomMinutes(
                      String(Math.max(1, Math.round(follow.refreshIntervalSeconds / 60))),
                    );
                  }
                  setCustomOpen(true);
                  return;
                }
                setCustomOpen(false);
                onSetInterval(follow, Number(value));
              }}
              className="input-base h-8 min-w-0 flex-1 py-0 text-[11.5px]"
              aria-label="定时刷新间隔"
            >
              {INTERVAL_PRESETS.map((preset) => (
                <option key={preset.value} value={preset.value}>
                  {preset.label}
                </option>
              ))}
              <option value="custom">自定义…</option>
            </select>
            {customOpen && (
              <>
                <input
                  type="number"
                  min={1}
                  max={10080}
                  value={customMinutes}
                  disabled={intervalBusy}
                  onChange={(e) => setCustomMinutes(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" && !intervalBusy) applyCustom();
                  }}
                  className="input-base h-8 w-[76px] py-0 font-mono text-[11.5px]"
                  aria-label="自定义刷新间隔（分钟）"
                />
                <span className="text-[11px] text-muted">分钟</span>
                <Button
                  size="sm"
                  variant="secondary"
                  loading={intervalBusy}
                  onClick={applyCustom}
                  className="h-8"
                >
                  应用
                </Button>
              </>
            )}
          </div>
        </div>

        <div className="mt-3 flex flex-wrap items-center gap-1.5 border-t border-white/[0.055] pt-2.5">
          <Button
            size="sm"
            variant="ghost"
            loading={refreshing}
            disabled={intervalBusy || refreshing}
            onClick={() => onRefresh(follow)}
            icon={!refreshing ? <RefreshCw size={12} /> : undefined}
            className="text-paper/70 hover:text-paper"
          >
            刷新
          </Button>
          <Button
            size="sm"
            variant="secondary"
            disabled={refreshing}
            onClick={() => onRecord(follow.url)}
            icon={<Radio size={12} />}
          >
            带入录制
          </Button>
          <Button
            size="sm"
            variant="ghost"
            disabled={refreshing || intervalBusy}
            onClick={() => onRemove(follow)}
            icon={<Trash2 size={12} />}
            aria-label="取消关注"
            className="ml-auto text-muted hover:bg-rec-500/10 hover:text-rec-400"
          />
        </div>
      </div>
    </article>
  );
}

function StatusBadge({ follow }: { follow: FollowItem }) {
  if (follow.status === "live") {
    return (
      <Badge tone="rec" dot>
        直播中
      </Badge>
    );
  }
  if (follow.status === "offline") {
    return <Badge tone="outline">未开播</Badge>;
  }
  return (
    <span title={follow.lastError ?? undefined}>
      <Badge tone="warn">未知</Badge>
    </span>
  );
}
