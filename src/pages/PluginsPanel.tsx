import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { Trans, useTranslation } from "react-i18next";
import {
  ArrowDown,
  ArrowUp,
  Boxes,
  Check,
  ChevronDown,
  Download,
  DownloadCloud,
  ExternalLink,
  Eye,
  EyeOff,
  FileText,
  FolderInput,
  Globe,
  KeyRound,
  Link2,
  Loader2,
  Package,
  Plus,
  RefreshCw,
  Search,
  ShieldAlert,
  Store,
  Trash2,
  Upload,
  Zap,
} from "lucide-react";
import type {
  AppErrorShape,
  Bootstrap,
  LoadedPluginView,
  PluginInstallProgressEvent,
  PluginIssue,
  StagedPluginInfo,
  StoreListing,
  StoreSearchProgressEvent,
  StoreSearchResult,
  StoreUpdate,
  StoreUpdatesProgressEvent,
} from "../lib/types";
import { api, normalizeError } from "../lib/ipc";
import { formatBytes, formatCompactNumber, formatRelative, pluginSourceLabel } from "../lib/format";
import {
  Badge,
  Button,
  ConfirmDialog,
  EmptyState,
  ErrorPanel,
  Notice,
  Toggle,
} from "../components/ui";
import { InstallConfirmModal } from "../components/InstallConfirmModal";
import { InstallProgressPanel } from "../components/InstallProgress";
import { ReleaseNotesModal } from "../components/ReleaseNotesModal";

type Tab = "installed" | "store" | "local";

interface PluginsPanelProps {
  bootstrap: Bootstrap;
  onRefresh: () => void;
  notify: (kind: "success" | "error" | "info", message: string) => void;
}

export function PluginsPanel({ bootstrap, onRefresh, notify }: PluginsPanelProps) {
  const { t } = useTranslation(["plugins", "common"]);
  const [tab, setTab] = useState<Tab>("installed");
  const [staged, setStaged] = useState<StagedPluginInfo | null>(null);
  const [toggleBusy, setToggleBusy] = useState<string | null>(null);
  const [reloadBusy, setReloadBusy] = useState<string | null>(null);
  const [removeTarget, setRemoveTarget] = useState<LoadedPluginView | null>(null);
  const [removeBusy, setRemoveBusy] = useState(false);
  const [approveTarget, setApproveTarget] = useState<{ plugin: LoadedPluginView; issue: PluginIssue } | null>(null);
  const [localBusy, setLocalBusy] = useState<"zip" | "folder" | "link" | null>(null);
  const [installProgress, setInstallProgress] = useState<PluginInstallProgressEvent | null>(null);
  const [expanded, setExpanded] = useState<Set<string>>(new Set());

  useEffect(() => {
    let disposed = false;
    const unlisten = listen<PluginInstallProgressEvent>("plugins://install-progress", (event) => {
      if (!disposed) setInstallProgress(event.payload);
    });
    return () => {
      disposed = true;
      void unlisten.then((fn) => fn()).catch(() => undefined);
    };
  }, []);

  const plugins = useMemo(() => [...bootstrap.plugins].sort((a, b) => a.order - b.order), [bootstrap.plugins]);
  const enabledCount = plugins.filter((p) => p.enabled && p.loaded).length;
  const localKind = localBusy === "link" ? "linked" : localBusy;
  const localProgress =
    installProgress &&
    localKind &&
    installProgress.kind === localKind &&
    installProgress.phase !== "done" &&
    installProgress.phase !== "error"
      ? installProgress
      : null;
  const activateProgress =
    installProgress &&
    installProgress.kind === "activate" &&
    staged &&
    installProgress.stagingId === staged.stagingId
      ? installProgress
      : null;

  const toggle = async (plugin: LoadedPluginView, enabled: boolean) => {
    setToggleBusy(plugin.id);
    try {
      await api.setPluginEnabled(plugin.id, enabled);
      onRefresh();
    } catch (e) {
      notify("error", normalizeError(e).message);
    } finally {
      setToggleBusy(null);
    }
  };

  const reload = async (plugin: LoadedPluginView, approved?: string[]) => {
    setReloadBusy(plugin.id);
    try {
      const result = await api.reloadPlugin(plugin.id, approved ?? null);
      if (result.issue) {
        notify("error", result.issue.message);
      } else if (result.reloaded) {
        notify(
          "success",
          t("toasts.reloaded", { name: plugin.name }) + (result.version ? ` · v${result.version}` : ""),
        );
      } else {
        notify("info", t("toasts.unchanged"));
      }
      setApproveTarget(null);
      onRefresh();
    } catch (e) {
      notify("error", normalizeError(e).message);
    } finally {
      setReloadBusy(null);
    }
  };

  const remove = async () => {
    if (!removeTarget) return;
    setRemoveBusy(true);
    try {
      await api.removePlugin(removeTarget.id);
      notify("success", t("toasts.uninstalled", { name: removeTarget.name }));
      setRemoveTarget(null);
      onRefresh();
    } catch (e) {
      notify("error", normalizeError(e).message);
    } finally {
      setRemoveBusy(false);
    }
  };

  const move = async (plugin: LoadedPluginView, direction: -1 | 1) => {
    const sorted = [...plugins];
    const index = sorted.findIndex((p) => p.id === plugin.id);
    const target = index + direction;
    if (index < 0 || target < 0 || target >= sorted.length) return;
    [sorted[index], sorted[target]] = [sorted[target], sorted[index]];
    try {
      await api.reorderPlugins(sorted.map((p) => p.id));
      onRefresh();
    } catch (e) {
      notify("error", normalizeError(e).message);
    }
  };

  const pickLocal = async (mode: "zip" | "folder" | "link") => {
    setLocalBusy(mode);
    try {
      const result =
        mode === "zip" ? await api.pickPluginZip() : await api.pickPluginFolder(mode === "link");
      if (result) setStaged(result);
    } catch (e) {
      notify("error", normalizeError(e).message);
    } finally {
      setLocalBusy(null);
    }
  };

  const toggleExpanded = (id: string) => {
    setExpanded((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  return (
    <div>
      <div className="mb-5 flex flex-wrap items-center justify-between gap-3">
        <div className="flex w-fit items-center gap-1 rounded-xl border border-white/[0.07] bg-black/20 p-1">
          <TabButton active={tab === "installed"} onClick={() => setTab("installed")} icon={<Boxes size={14} />}>
            {t("tabs.installed")}
            <span className="ml-0.5 rounded-md bg-white/[0.06] px-1.5 text-[10.5px] text-paper/55">{plugins.length}</span>
          </TabButton>
          <TabButton active={tab === "store"} onClick={() => setTab("store")} icon={<Store size={14} />}>
            {t("tabs.store")}
          </TabButton>
          <TabButton active={tab === "local"} onClick={() => setTab("local")} icon={<FolderInput size={14} />}>
            {t("tabs.local")}
          </TabButton>
        </div>
        {tab !== "local" && (
          <Button variant="secondary" size="sm" onClick={() => setTab("local")} icon={<Plus size={14} />}>
            {t("tabs.local")}
          </Button>
        )}
      </div>

      {tab === "installed" && (
        <div className="space-y-3">
          <div className="flex flex-wrap items-center justify-between gap-2 px-1">
            <div className="text-[11.5px] text-muted">
              {t("installed.summary", { count: enabledCount })}
            </div>
            <div className="flex items-center gap-3 text-[11px] text-muted">
              <span className="inline-flex items-center gap-1.5">
                <Zap size={11} className="text-ok-400" />
                {t("installed.hotReloadHint")}
              </span>
            </div>
          </div>
          {plugins.length === 0 ? (
            <div className="panel">
              <EmptyState
                icon={<Package size={26} />}
                title={t("installed.emptyTitle")}
                description={t("installed.emptyDescription")}
                action={
                  <div className="flex flex-wrap justify-center gap-2">
                    <Button variant="primary" onClick={() => setTab("store")} icon={<Store size={15} />}>
                      {t("installed.browseStore")}
                    </Button>
                    <Button variant="secondary" onClick={() => setTab("local")} icon={<FolderInput size={15} />}>
                      {t("tabs.local")}
                    </Button>
                  </div>
                }
              />
            </div>
          ) : (
            plugins.map((plugin, idx) => (
              <PluginCard
                key={plugin.id}
                plugin={plugin}
                first={idx === 0}
                last={idx === plugins.length - 1}
                toggleBusy={toggleBusy === plugin.id}
                reloadBusy={reloadBusy === plugin.id}
                expanded={expanded.has(plugin.id)}
                onToggle={(enabled) => toggle(plugin, enabled)}
                onReload={() => reload(plugin)}
                onApprovePermissions={() => {
                  if (plugin.issue?.pendingNetwork.length) {
                    setApproveTarget({ plugin, issue: plugin.issue });
                  }
                }}
                onRemove={() => setRemoveTarget(plugin)}
                onMoveUp={() => move(plugin, -1)}
                onMoveDown={() => move(plugin, 1)}
                onExpand={() => toggleExpanded(plugin.id)}
              />
            ))
          )}
          <div className="panel-flat mt-4 flex items-start gap-3 p-4">
            <ShieldAlert size={16} className="mt-0.5 shrink-0 text-muted" />
            <p className="text-[11.5px] leading-relaxed text-muted">
              {t("installed.securityNote")}
            </p>
          </div>
        </div>
      )}

      {tab === "store" && (
        <StoreTab
          bootstrap={bootstrap}
          notify={notify}
          onRefresh={onRefresh}
          setStaged={setStaged}
          installProgress={installProgress}
        />
      )}

      {tab === "local" && (
        <div className="space-y-4">
          <div className="grid gap-3 lg:grid-cols-3">
            <LocalCard
              icon={<Upload size={20} />}
              title={t("local.zip.title")}
              description={t("local.zip.description")}
              actionLabel={t("local.zip.action")}
              busy={localBusy === "zip"}
              disabled={localBusy !== null}
              onClick={() => pickLocal("zip")}
            />
            <LocalCard
              icon={<FolderInput size={20} />}
              title={t("local.folder.title")}
              description={t("local.folder.description")}
              actionLabel={t("local.folder.action")}
              busy={localBusy === "folder"}
              disabled={localBusy !== null}
              onClick={() => pickLocal("folder")}
            />
            <LocalCard
              icon={<Link2 size={20} />}
              title={t("local.link.title")}
              description={t("local.link.description")}
              actionLabel={t("local.link.action")}
              busy={localBusy === "link"}
              disabled={localBusy !== null}
              onClick={() => pickLocal("link")}
              accent
            />
          </div>

          {localProgress && <InstallProgressPanel progress={localProgress} className="mt-0" />}

          <div className="panel p-5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <h3 className="font-display text-[14px] font-semibold text-paper">{t("local.conventions.title")}</h3>
              <Badge tone="outline">API v1</Badge>
            </div>
            <div className="mt-3 grid gap-4 sm:grid-cols-2">
              <div>
                <div className="text-[11px] font-medium uppercase tracking-wider text-muted">{t("local.conventions.storeHeading")}</div>
                <ul className="mt-2 space-y-1.5 text-[12px] leading-relaxed text-paper/70">
                  <li>
                    · <Trans ns="plugins" i18nKey="local.conventions.storeTopic" components={{ code: <code className="rounded bg-black/30 px-1 py-0.5 font-mono text-[11px] text-rec-400" /> }} />
                  </li>
                  <li>
                    · <Trans ns="plugins" i18nKey="local.conventions.storeRelease" components={{ code: <code className="rounded bg-black/30 px-1 py-0.5 font-mono text-[11px]" /> }} />
                  </li>
                  <li>· {t("local.conventions.storeLatestOnly")}</li>
                </ul>
              </div>
              <div>
                <div className="text-[11px] font-medium uppercase tracking-wider text-muted">{t("local.conventions.structureHeading")}</div>
                <pre className="mt-2 overflow-x-auto rounded-xl border border-white/[0.06] bg-black/30 p-3 font-mono text-[11px] leading-relaxed text-paper/65">
{`live-recorder-plugin.json
dist/index.js
icon.png (${t("local.conventions.optional")})
README.md (${t("local.conventions.optional")})`}
                </pre>
              </div>
            </div>
            <div className="mt-4">
              <div className="mb-2 text-[11px] font-medium uppercase tracking-wider text-muted">{t("local.conventions.manifestHeading")}</div>
              <pre className="overflow-x-auto rounded-xl border border-white/[0.06] bg-black/30 p-3.5 font-mono text-[11px] leading-relaxed text-paper/65">
{`{
  "schemaVersion": 1,
  "id": "com.example.demo",
  "name": "Demo Live",
  "version": "1.0.0",
  "apiVersion": 1,
  "entry": "dist/index.js",
  "match": ["https://example.com/*"],
  "permissions": { "network": ["api.example.com", "*.cdn.example.com"] }
}`}
              </pre>
            </div>
            <p className="mt-3 text-[11.5px] leading-relaxed text-muted">
              <Trans
                ns="plugins"
                i18nKey="local.conventions.entryNote"
                components={{ code: <code className="font-mono text-paper/70" /> }}
              />
            </p>
          </div>
        </div>
      )}

      <InstallConfirmModal
        staged={staged}
        progress={activateProgress}
        onClose={(installed) => {
          setStaged(null);
          if (installed) {
            notify("success", t("toasts.installed"));
            onRefresh();
            setTab("installed");
          }
        }}
        onError={(message) => notify("error", message)}
      />

      <ConfirmDialog
        open={removeTarget !== null}
        title={t("removeDialog.title")}
        message={
          <span>
            {t(
              removeTarget?.source.kind === "linked"
                ? "removeDialog.messageLinked"
                : "removeDialog.message",
              { name: removeTarget?.name },
            )}
          </span>
        }
        confirmLabel={t("removeDialog.confirm")}
        danger
        busy={removeBusy}
        onCancel={() => setRemoveTarget(null)}
        onConfirm={remove}
      />

      <ConfirmDialog
        open={approveTarget !== null}
        title={t("approveDialog.title")}
        message={
          <div className="space-y-2">
            <p>{t("approveDialog.message", { name: approveTarget?.plugin.name })}</p>
            <div className="flex flex-wrap gap-1.5">
              {approveTarget?.issue.pendingNetwork.map((d) => (
                <span key={d} className="rounded-lg border border-warn-400/25 bg-warn-400/[0.07] px-2 py-1 font-mono text-[11px] text-warn-400">
                  {d}
                </span>
              ))}
            </div>
          </div>
        }
        confirmLabel={t("approveDialog.confirm")}
        busy={reloadBusy === approveTarget?.plugin.id}
        onCancel={() => setApproveTarget(null)}
        onConfirm={() => {
          if (approveTarget) reload(approveTarget.plugin, approveTarget.issue.pendingNetwork);
        }}
      />
    </div>
  );
}

function TabButton({
  active,
  onClick,
  icon,
  children,
}: {
  active: boolean;
  onClick: () => void;
  icon: React.ReactNode;
  children: React.ReactNode;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      className={
        "inline-flex items-center gap-1.5 rounded-lg px-3 py-1.5 text-[12.5px] font-medium transition-colors " +
        (active ? "bg-white/[0.09] text-paper shadow-sm" : "text-muted hover:bg-white/[0.04] hover:text-paper/80")
      }
    >
      {icon}
      {children}
    </button>
  );
}

function PluginCard({
  plugin,
  first,
  last,
  toggleBusy,
  reloadBusy,
  expanded,
  onToggle,
  onReload,
  onApprovePermissions,
  onRemove,
  onMoveUp,
  onMoveDown,
  onExpand,
}: {
  plugin: LoadedPluginView;
  first: boolean;
  last: boolean;
  toggleBusy: boolean;
  reloadBusy: boolean;
  expanded: boolean;
  onToggle: (enabled: boolean) => void;
  onReload: () => void;
  onApprovePermissions: () => void;
  onRemove: () => void;
  onMoveUp: () => void;
  onMoveDown: () => void;
  onExpand: () => void;
}) {
  const { t } = useTranslation(["plugins", "common"]);
  const pending = plugin.issue?.kind === "pending_permissions";
  const hasError = plugin.issue && !pending;
  return (
    <div
      className={
        "panel relative overflow-hidden transition-colors " +
        (plugin.enabled ? "" : "opacity-80") +
        (pending ? " border-warn-400/25" : hasError ? " border-rec-500/20" : "")
      }
    >
      {pending && <div className="absolute inset-x-0 top-0 h-px bg-gradient-to-r from-transparent via-warn-400/80 to-transparent" />}
      <div className="flex flex-col gap-4 p-5 lg:flex-row">
        <div className="flex items-start gap-4 lg:w-[290px] lg:shrink-0">
          <div className="grid h-12 w-12 shrink-0 place-items-center overflow-hidden rounded-xl border border-white/[0.08] bg-white/[0.04]">
            {plugin.iconDataUrl ? (
              <img src={plugin.iconDataUrl} alt="" className="h-full w-full object-cover" />
            ) : (
              <Package size={20} className="text-paper/45" />
            )}
          </div>
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="truncate font-display text-[14.5px] font-semibold text-paper">{plugin.name}</span>
              <span className="rounded bg-white/[0.06] px-1.5 py-0.5 font-mono text-[10px] text-paper/50">v{plugin.version}</span>
            </div>
            <div className="mt-1 flex flex-wrap items-center gap-1.5">
              <Badge tone={plugin.source.kind === "store" ? "violet" : plugin.source.kind === "linked" ? "info" : "outline"}>
                {pluginSourceLabel(plugin.source.kind)}
              </Badge>
              {!plugin.loaded && <Badge tone="warn">{t("card.notLoaded")}</Badge>}
              {pending && <Badge tone="warn">{t("card.pendingPermissions")}</Badge>}
            </div>
            <div className="mt-2 line-clamp-2 text-[11.5px] leading-relaxed text-muted">
              {plugin.description || t("card.noDescription")}
            </div>
          </div>
        </div>

        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-start justify-between gap-3">
            <div className="flex min-w-0 flex-wrap gap-1.5">
              {plugin.matchPatterns.slice(0, 2).map((p) => (
                <span key={p} className="max-w-[260px] truncate rounded-md bg-black/25 px-2 py-0.5 font-mono text-[10.5px] text-paper/50">
                  {p}
                </span>
              ))}
              {plugin.matchPatterns.length > 2 && (
                <span className="rounded-md bg-black/25 px-2 py-0.5 font-mono text-[10.5px] text-paper/40">
                  +{plugin.matchPatterns.length - 2}
                </span>
              )}
              {plugin.networkPermissions.length > 0 && (
                <span className="inline-flex items-center gap-1 rounded-md bg-black/25 px-2 py-0.5 text-[10.5px] text-paper/45">
                  <Globe size={10} />
                  {t("common:counts.domains", { count: plugin.networkPermissions.length })}
                </span>
              )}
            </div>
            <div className="flex shrink-0 items-center gap-2">
              <span className="text-[11px] text-muted">{plugin.enabled ? t("common:enabled") : t("common:disabled")}</span>
              <Toggle checked={plugin.enabled} onChange={onToggle} disabled={toggleBusy} label={t("card.toggleLabel", { name: plugin.name })} />
            </div>
          </div>

          {plugin.issue && (
            <div className={"mt-3 rounded-xl border px-3.5 py-3 " + (pending ? "border-warn-400/20 bg-warn-400/[0.055]" : "border-rec-500/20 bg-rec-500/[0.055]")}>
              <div className="flex items-start gap-2">
                <ShieldAlert size={14} className={"mt-0.5 shrink-0 " + (pending ? "text-warn-400" : "text-rec-400")} />
                <div className="min-w-0 flex-1">
                  <div className="text-[12px] font-medium text-paper/85">{plugin.issue.message}</div>
                  {pending && (
                    <div className="mt-1.5 flex flex-wrap gap-1">
                      {plugin.issue.pendingNetwork.map((d) => (
                        <span key={d} className="rounded bg-black/25 px-1.5 py-0.5 font-mono text-[10.5px] text-warn-400">
                          {d}
                        </span>
                      ))}
                    </div>
                  )}
                  {plugin.issue.details && (
                    <details className="mt-1.5">
                      <summary className="cursor-pointer text-[11px] text-muted hover:text-paper/75">{t("card.details")}</summary>
                      <pre className="selectable mt-1.5 max-h-40 overflow-auto whitespace-pre-wrap rounded bg-black/30 p-2.5 font-mono text-[10.5px] text-paper/55">
                        {plugin.issue.details}
                      </pre>
                    </details>
                  )}
                  <div className="mt-2 flex gap-2">
                    {pending ? (
                      <Button size="sm" variant="secondary" onClick={onApprovePermissions}>
                        {t("card.approveReload")}
                      </Button>
                    ) : (
                      <Button size="sm" variant="secondary" onClick={onReload} loading={reloadBusy}>
                        {t("card.reload")}
                      </Button>
                    )}
                  </div>
                </div>
              </div>
            </div>
          )}

          <div className="mt-3 flex flex-wrap items-center justify-between gap-2">
            <button
              type="button"
              onClick={onExpand}
              className="inline-flex items-center gap-1 text-[11px] text-muted transition-colors hover:text-paper/80"
            >
              <ChevronDown size={12} className={"transition-transform " + (expanded ? "rotate-180" : "")} />
              {expanded ? t("card.hideDetails") : t("card.permissionsAndSource")}
              <span className="ml-1 font-mono text-[10px] text-muted/60">gen {plugin.generation || "—"}</span>
            </button>
            <div className="flex items-center gap-1">
              <Button size="sm" variant="ghost" onClick={onMoveUp} disabled={first} aria-label={t("card.moveUp")} title={t("card.moveUpHint")}>
                <ArrowUp size={13} />
              </Button>
              <Button size="sm" variant="ghost" onClick={onMoveDown} disabled={last} aria-label={t("card.moveDown")} title={t("card.moveDownHint")}>
                <ArrowDown size={13} />
              </Button>
              <Button
                size="sm"
                variant="ghost"
                onClick={onReload}
                loading={reloadBusy}
                icon={!reloadBusy ? <RefreshCw size={12} /> : undefined}
                title={t("card.reloadFromDisk")}
              >
                {t("card.reloadAction")}
              </Button>
              <Button
                size="sm"
                variant="ghost"
                onClick={onRemove}
                icon={<Trash2 size={12} />}
                className="text-muted hover:bg-rec-500/10 hover:text-rec-400"
              >
                {t("card.uninstall")}
              </Button>
            </div>
          </div>

          {expanded && (
            <div className="mt-3 grid gap-3 rounded-xl border border-white/[0.055] bg-black/15 p-3 sm:grid-cols-2">
              <div>
                <div className="text-[10.5px] uppercase tracking-wider text-muted">{t("card.approvedDomains")}</div>
                <div className="mt-1.5 space-y-1">
                  {plugin.networkPermissions.length === 0 ? (
                    <span className="text-[11.5px] text-muted">{t("card.noNetwork")}</span>
                  ) : (
                    plugin.networkPermissions.map((d) => (
                      <div key={d} className="flex items-center gap-1.5 font-mono text-[10.5px] text-paper/55">
                        <Check size={10} className={plugin.approvedNetwork.includes(d) ? "text-ok-400" : "text-warn-400"} />
                        {d}
                      </div>
                    ))
                  )}
                </div>
              </div>
              <div>
                <div className="text-[10.5px] uppercase tracking-wider text-muted">{t("card.source")}</div>
                <div className="mt-1.5 space-y-1 text-[11px] text-paper/55">
                  {plugin.source.repo && (
                    <div className="flex items-center gap-1.5 font-mono">
                      <ExternalLink size={10} />
                      {plugin.source.repo}
                      {plugin.source.releaseTag ? ` @ ${plugin.source.releaseTag}` : ""}
                    </div>
                  )}
                  {plugin.source.originalPath && (
                    <div className="break-all font-mono text-[10.5px]">{plugin.source.originalPath}</div>
                  )}
                  <div>
                    <Trans
                      ns="plugins"
                      i18nKey="card.pluginId"
                      values={{ id: plugin.id }}
                      components={{ mono: <span className="font-mono" /> }}
                    />
                  </div>
                </div>
              </div>
              {plugin.matchPatterns.length > 0 && (
                <div className="sm:col-span-2">
                  <div className="text-[10.5px] uppercase tracking-wider text-muted">{t("card.allMatchRules")}</div>
                  <div className="mt-1.5 flex flex-wrap gap-1">
                    {plugin.matchPatterns.map((p) => (
                      <span key={p} className="rounded bg-white/[0.035] px-1.5 py-0.5 font-mono text-[10px] text-paper/45">
                        {p}
                      </span>
                    ))}
                  </div>
                </div>
              )}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}

function LocalCard({
  icon,
  title,
  description,
  actionLabel,
  busy,
  disabled,
  onClick,
  accent = false,
}: {
  icon: React.ReactNode;
  title: string;
  description: string;
  actionLabel: string;
  busy: boolean;
  disabled: boolean;
  onClick: () => void;
  accent?: boolean;
}) {
  return (
    <div className={"panel flex flex-col p-5 " + (accent ? "border-info-400/20" : "")}>
      <div
        className={
          "mb-3 grid h-10 w-10 place-items-center rounded-xl border " +
          (accent
            ? "border-info-400/20 bg-info-400/[0.07] text-info-400"
            : "border-white/[0.08] bg-white/[0.035] text-paper/65")
        }
      >
        {icon}
      </div>
      <h3 className="font-display text-[14px] font-semibold text-paper">{title}</h3>
      <p className="mt-1.5 flex-1 text-[11.5px] leading-relaxed text-muted">{description}</p>
      <Button
        variant={accent ? "secondary" : "secondary"}
        size="sm"
        className="mt-4 w-full"
        onClick={onClick}
        loading={busy}
        disabled={disabled}
        icon={busy ? undefined : <FolderInput size={13} />}
      >
        {actionLabel}
      </Button>
    </div>
  );
}

function StoreTab({
  bootstrap,
  notify,
  onRefresh,
  setStaged,
  installProgress,
}: {
  bootstrap: Bootstrap;
  notify: (kind: "success" | "error" | "info", message: string) => void;
  onRefresh: () => void;
  setStaged: (s: StagedPluginInfo | null) => void;
  installProgress: PluginInstallProgressEvent | null;
}) {
  const { t } = useTranslation(["plugins", "common"]);
  const [query, setQuery] = useState("");
  const [submittedQuery, setSubmittedQuery] = useState("");
  const [loading, setLoading] = useState(true);
  const [searchProgress, setSearchProgress] = useState<StoreSearchProgressEvent | null>(null);
  const [updatesProgress, setUpdatesProgress] = useState<StoreUpdatesProgressEvent | null>(null);
  const [privateItems, setPrivateItems] = useState<StoreListing[]>([]);
  const [privateTotal, setPrivateTotal] = useState(0);
  const [items, setItems] = useState<StoreListing[]>([]);
  const [total, setTotal] = useState(0);
  const [page, setPage] = useState(1);
  const [pageSize, setPageSize] = useState(20);
  const [totalPages, setTotalPages] = useState(0);
  const [downloadsRanked, setDownloadsRanked] = useState(false);
  const [limited, setLimited] = useState(false);
  const [error, setError] = useState<AppErrorShape | null>(null);
  const [inspecting, setInspecting] = useState<string | null>(null);
  const [installError, setInstallError] = useState<AppErrorShape | null>(null);
  const [lastInspectRepo, setLastInspectRepo] = useState<string | null>(null);
  const [updates, setUpdates] = useState<Record<string, StoreUpdate>>({});
  const [icons, setIcons] = useState<Record<string, string>>({});
  const [iconRefreshToken, setIconRefreshToken] = useState(0);
  const [notesTarget, setNotesTarget] = useState<{ item: StoreListing; update: StoreUpdate } | null>(null);
  const [checking, setChecking] = useState(false);
  const [token, setToken] = useState("");
  const [showToken, setShowToken] = useState(false);
  const [tokenSaved, setTokenSaved] = useState(bootstrap.githubTokenSet);
  const [savingToken, setSavingToken] = useState(false);
  const [tokenOpen, setTokenOpen] = useState(!bootstrap.githubTokenSet);
  const tokenInputRef = useRef<HTMLInputElement | null>(null);
  const requestSeq = useRef(0);
  const requestedIcons = useRef<Set<string>>(new Set());
  const lastIconRefreshToken = useRef(0);

  const openTokenConfig = () => {
    setTokenOpen(true);
    window.setTimeout(() => tokenInputRef.current?.focus(), 0);
  };

  const applyResult = useCallback((result: StoreSearchResult) => {
    setPrivateItems(result.privateItems);
    setPrivateTotal(result.privateTotal);
    setItems(result.items);
    setTotal(result.total);
    setPage(result.page);
    setPageSize(result.pageSize);
    setTotalPages(result.totalPages);
    setDownloadsRanked(result.downloadsRanked);
    setLimited(result.limited);
  }, []);

  const clearResult = useCallback(() => {
    setPrivateItems([]);
    setPrivateTotal(0);
    setItems([]);
    setTotal(0);
    setPage(1);
    setTotalPages(0);
  }, []);

  const applyUpdates = useCallback((list: StoreUpdate[]) => {
    const map: Record<string, StoreUpdate> = {};
    for (const update of list) map[update.repo] = update;
    setUpdates(map);
  }, []);

  const installedKey = useMemo(
    () =>
      bootstrap.plugins
        .filter((plugin) => plugin.source.kind === "store" && plugin.source.repo)
        .map((plugin) => `${plugin.source.repo}@${plugin.source.releaseTag ?? plugin.version}`)
        .sort()
        .join("|"),
    [bootstrap.plugins],
  );

  const visibleRepos = useMemo(
    () => Array.from(new Set([...privateItems, ...items].map((item) => item.repo))),
    [privateItems, items],
  );

  useEffect(() => {
    let disposed = false;
    const unlisten = listen<StoreUpdate[]>("store://updates", (event) => {
      if (!disposed) applyUpdates(event.payload);
    });
    return () => {
      disposed = true;
      void unlisten.then((fn) => fn()).catch(() => undefined);
    };
  }, [applyUpdates]);

  useEffect(() => {
    let disposed = false;
    const unlisten = listen<StoreSearchProgressEvent>("store://search-progress", (event) => {
      if (!disposed) setSearchProgress(event.payload);
    });
    return () => {
      disposed = true;
      void unlisten.then((fn) => fn()).catch(() => undefined);
    };
  }, []);

  useEffect(() => {
    let disposed = false;
    const unlisten = listen<StoreUpdatesProgressEvent>("store://updates-progress", (event) => {
      if (!disposed) setUpdatesProgress(event.payload);
    });
    return () => {
      disposed = true;
      void unlisten.then((fn) => fn()).catch(() => undefined);
    };
  }, []);

  useEffect(() => {
    // Hydrate update state from the backend snapshot (kept fresh by the periodic scheduler);
    // this only talks to GitHub when the snapshot is missing or stale.
    let cancelled = false;
    api
      .storeCheckUpdates(false)
      .then((result) => {
        if (!cancelled) applyUpdates(result);
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, [applyUpdates, installedKey]);

  useEffect(() => {
    const force = iconRefreshToken !== lastIconRefreshToken.current;
    lastIconRefreshToken.current = iconRefreshToken;
    const targets = force
      ? visibleRepos
      : visibleRepos.filter(
          (repo) => !(repo in icons) && !requestedIcons.current.has(repo),
        );
    if (targets.length === 0) return;
    for (const repo of targets) requestedIcons.current.add(repo);
    api
      .storeIcons(targets, force)
      .then((result) => {
        setIcons((prev) => {
          if (!force) return { ...prev, ...result };
          // A forced refresh discards cached icons for the requested repositories before
          // merging fresh results so replaced or removed icons are reflected.
          const next = { ...prev };
          for (const repo of targets) delete next[repo];
          return { ...next, ...result };
        });
      })
      .catch(() => {
        for (const repo of targets) requestedIcons.current.delete(repo);
      });
  }, [visibleRepos, icons, iconRefreshToken]);

  const load = useCallback(
    async (q: string, nextPage: number, options?: { force?: boolean }) => {
      const seq = ++requestSeq.current;
      const force = options?.force ?? false;
      setSearchProgress(null);

      let cached: StoreSearchResult | null = null;
      try {
        cached = await api.storeCachedSearch(q, nextPage);
      } catch {
        cached = null;
      }
      if (seq !== requestSeq.current) return;

      if (cached) {
        // Render cached data immediately and refresh silently in the background.
        applyResult(cached);
        setError(null);
        setLoading(false);
        try {
          const fresh = await api.storeSearch(q, nextPage, force);
          if (seq === requestSeq.current) {
            applyResult(fresh);
            setIconRefreshToken((token) => token + 1);
          }
        } catch {
          // Keep showing cached data without surfacing background refresh errors.
        } finally {
          if (seq === requestSeq.current) setSearchProgress(null);
        }
        return;
      }

      setLoading(true);
      setError(null);
      try {
        const result = await api.storeSearch(q, nextPage, force);
        if (seq !== requestSeq.current) return;
        applyResult(result);
        setIconRefreshToken((token) => token + 1);
      } catch (e) {
        if (seq !== requestSeq.current) return;
        setError(normalizeError(e));
        clearResult();
      } finally {
        if (seq === requestSeq.current) {
          setLoading(false);
          setSearchProgress(null);
        }
      }
    },
    [applyResult, clearResult],
  );

  const saveToken = async (clear = false) => {
    setSavingToken(true);
    try {
      const hasToken = await api.setGithubToken(clear ? null : token.trim() || null);
      setTokenSaved(hasToken);
      setToken("");
      requestedIcons.current.clear();
      notify("success", hasToken ? t("toasts.tokenSaved") : t("toasts.tokenCleared"));
      onRefresh();
      // The token changes which private repositories GitHub returns and enables
      // download-count ranking; drop cached/visible results and refresh from page 1.
      clearResult();
      setError(null);
      setLoading(true);
      await load(submittedQuery, 1, { force: true });
      // The token changes which repositories are accessible; refresh update state as well.
      void api
        .storeCheckUpdates(false)
        .then(applyUpdates)
        .catch(() => undefined);
    } catch (e) {
      notify("error", normalizeError(e).message);
    } finally {
      setSavingToken(false);
    }
  };

  useEffect(() => {
    // Load the full store list immediately; searching is optional.
    void load("", 1);
  }, [load]);

  const submit = (e?: React.FormEvent) => {
    e?.preventDefault();
    const q = query.trim();
    setSubmittedQuery(q);
    void load(q, 1);
  };

  const goToPage = (nextPage: number) => {
    if (loading) return;
    if (nextPage < 1 || nextPage > totalPages || nextPage === page) return;
    void load(submittedQuery, nextPage);
  };

  const checkUpdates = async () => {
    setChecking(true);
    setUpdatesProgress(null);
    try {
      const result = await api.storeCheckUpdates(true);
      applyUpdates(result);
      setIconRefreshToken((token) => token + 1);
      const count = result.filter((u) => u.updateAvailable).length;
      const failures = result.filter((u) => u.error);
      if (count > 0) notify("success", t("toasts.updatesAvailable", { count }));
      else if (failures.length > 0) notify("error", failures[0].error ?? t("toasts.updateCheckFailed"));
      else notify("info", t("toasts.allUpToDate"));
    } catch (e) {
      notify("error", normalizeError(e).message);
    } finally {
      setChecking(false);
      setUpdatesProgress(null);
    }
  };

  const inspect = async (repo: string) => {
    setInspecting(repo);
    setLastInspectRepo(repo);
    setInstallError(null);
    try {
      const staged = await api.storeInspect(repo);
      setStaged(staged);
    } catch (e) {
      const parsed = normalizeError(e);
      setInstallError(parsed);
      notify("error", parsed.message);
    } finally {
      setInspecting(null);
    }
  };

  const retryInstall = () => {
    if (lastInspectRepo) void inspect(lastInspectRepo);
  };

  const installedRepos = new Set(
    bootstrap.plugins.filter((p) => p.source.kind === "store" && p.source.repo).map((p) => p.source.repo!),
  );

  return (
    <div className="space-y-4">
      <div className="panel p-4">
        <form onSubmit={submit} className="flex flex-col gap-2.5 sm:flex-row">
          <div className="relative flex-1">
            <Search size={15} className="pointer-events-none absolute left-3.5 top-1/2 -translate-y-1/2 text-muted" />
            <input
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder={t("store.searchPlaceholder")}
              className="input-base h-10 pl-9"
              spellCheck={false}
            />
          </div>
          <Button type="submit" variant="primary" loading={loading} icon={!loading ? <Search size={14} /> : undefined}>
            {t("store.search")}
          </Button>
          <Button
            type="button"
            variant="secondary"
            onClick={checkUpdates}
            loading={checking}
            icon={!checking ? <RefreshCw size={14} /> : undefined}
          >
            {t("store.checkUpdates")}
          </Button>
        </form>
        {loading && searchProgress && searchProgress.phase !== "done" && (
          <div className="mt-2.5 flex items-center gap-2 text-[11px] text-muted">
            <Loader2 size={12} className="shrink-0 animate-spin text-info-400" />
            {searchProgress.phase === "public"
              ? t("store.progress.searchPublic")
              : searchProgress.phase === "private"
                ? t("store.progress.searchPrivate")
                : t("store.progress.downloads", {
                    done: searchProgress.done,
                    total: searchProgress.total,
                  })}
          </div>
        )}
        {checking && updatesProgress && (
          <div className="mt-2.5 flex items-center gap-2 text-[11px] text-muted">
            <Loader2 size={12} className="shrink-0 animate-spin text-info-400" />
            <span>
              {t("store.progress.checkUpdates", {
                done: updatesProgress.done,
                total: updatesProgress.total,
              })}
            </span>
            {updatesProgress.repo && (
              <span className="truncate font-mono text-muted/70">{updatesProgress.repo}</span>
            )}
          </div>
        )}
        <div className="mt-2.5 flex flex-wrap items-center gap-x-4 gap-y-1 text-[11px] text-muted">
          <span className="inline-flex items-center gap-1.5">
            <Globe size={11} />
            <Trans ns="plugins" i18nKey="store.dataSource" components={{ code: <code className="font-mono text-paper/60" /> }} />
          </span>
          <span>{t("store.releaseNote")}</span>
          {!bootstrap.githubTokenSet && (
            <button
              type="button"
              onClick={openTokenConfig}
              className="text-paper/55 underline decoration-white/15 underline-offset-2 hover:text-paper"
            >
              {t("store.rateLimitHint")}
            </button>
          )}
        </div>
      </div>

      <div className="panel p-4">
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="flex items-start gap-3">
            <div className="grid h-8 w-8 shrink-0 place-items-center rounded-lg border border-white/[0.07] bg-white/[0.035] text-paper/60">
              <KeyRound size={14} />
            </div>
            <div>
              <div className="flex flex-wrap items-center gap-2 text-[12.5px] font-medium text-paper">
                {t("store.token.title")}
                {tokenSaved && <Badge tone="ok">{t("common:actions.saved")}</Badge>}
              </div>
              <div className="mt-0.5 text-[11px] leading-relaxed text-muted">
                <Trans
                  ns="plugins"
                  i18nKey="store.token.description"
                  components={{ code: <code className="font-mono text-paper/65" /> }}
                />
              </div>
            </div>
          </div>
          <Button size="sm" variant="ghost" onClick={() => setTokenOpen((v) => !v)}>
            {tokenOpen ? t("store.token.collapse") : tokenSaved ? t("store.token.replace") : t("store.token.configure")}
          </Button>
        </div>
        {tokenOpen && (
          <div className="mt-3 border-t border-white/[0.055] pt-3">
            <div className="flex flex-col gap-2 sm:flex-row">
              <div className="relative flex-1">
                <input
                  ref={tokenInputRef}
                  type={showToken ? "text" : "password"}
                  value={token}
                  onChange={(e) => setToken(e.target.value)}
                  placeholder={tokenSaved ? t("store.token.placeholderSaved") : t("store.token.placeholder")}
                  className="input-base pr-10 font-mono text-[12px]"
                  spellCheck={false}
                  autoComplete="off"
                />
                <button
                  type="button"
                  onClick={() => setShowToken((v) => !v)}
                  className="absolute right-2.5 top-1/2 -translate-y-1/2 text-muted transition-colors hover:text-paper"
                  aria-label={showToken ? t("store.token.hide") : t("store.token.show")}
                >
                  {showToken ? <EyeOff size={14} /> : <Eye size={14} />}
                </button>
              </div>
              <Button
                variant="secondary"
                onClick={() => saveToken(false)}
                loading={savingToken}
                disabled={!token.trim()}
              >
                {t("store.token.save")}
              </Button>
              {tokenSaved && (
                <Button
                  variant="ghost"
                  onClick={() => saveToken(true)}
                  disabled={savingToken}
                  icon={<Trash2 size={13} />}
                >
                  {t("common:actions.clear")}
                </Button>
              )}
            </div>
            <p className="mt-2 text-[11px] leading-relaxed text-muted">
              {t("store.token.note")}
            </p>
          </div>
        )}
      </div>

      {installError && (
        <div className="panel p-4">
          <ErrorPanel
            title={t("store.installError.title")}
            message={installError.message}
            details={installError.details}
            code={installError.code}
            action={
              <>
                <Button size="sm" variant="secondary" onClick={retryInstall} disabled={inspecting !== null}>
                  {t("common:actions.retry")}
                </Button>
                {(installError.code === "GITHUB_AUTH" ||
                  installError.code === "GITHUB_FORBIDDEN" ||
                  installError.code === "GITHUB_NOT_FOUND" ||
                  installError.code === "STORE_DOWNLOAD") && (
                  <Button size="sm" variant="ghost" onClick={openTokenConfig}>
                    {t("store.token.configure")}
                  </Button>
                )}
              </>
            }
          />
        </div>
      )}

      {error ? (
        <div className="panel p-4">
          <ErrorPanel
            title={t("store.loadError.title")}
            message={error.message}
            details={error.details}
            code={error.code}
            action={
              <>
                <Button
                  size="sm"
                  variant="secondary"
                  onClick={() => void load(submittedQuery, 1, { force: true })}
                >
                  {t("common:actions.retry")}
                </Button>
                {(error.code === "GITHUB_RATE_LIMIT" ||
                  error.code === "GITHUB_AUTH" ||
                  error.code === "GITHUB_FORBIDDEN" ||
                  error.code === "GITHUB_NOT_FOUND") && (
                  <Button size="sm" variant="ghost" onClick={openTokenConfig}>
                    {t("store.token.configure")}
                  </Button>
                )}
              </>
            }
          />
        </div>
      ) : loading && privateItems.length === 0 && items.length === 0 ? (
        <div className="grid gap-3 lg:grid-cols-2">
          {[0, 1, 2, 3].map((i) => (
            <div key={i} className="panel flex gap-4 p-4">
              <div className="h-11 w-11 shrink-0 rounded-xl skeleton" />
              <div className="flex-1 space-y-2">
                <div className="h-3.5 w-1/3 rounded skeleton" />
                <div className="h-3 w-2/3 rounded skeleton" />
                <div className="h-3 w-1/2 rounded skeleton" />
              </div>
            </div>
          ))}
        </div>
      ) : privateItems.length === 0 && items.length === 0 ? (
        <div className="panel">
          <EmptyState
            icon={<Store size={25} />}
            title={submittedQuery ? t("store.empty.searchTitle") : t("store.empty.title")}
            description={
              submittedQuery
                ? t("store.empty.searchDescription", { query: submittedQuery })
                : t("store.empty.description")
            }
            action={
              submittedQuery ? (
                <Button
                  variant="secondary"
                  size="sm"
                  onClick={() => {
                    setQuery("");
                    setSubmittedQuery("");
                    void load("", 1);
                  }}
                >
                  {t("store.empty.viewAll")}
                </Button>
              ) : (
                <Button variant="secondary" size="sm" onClick={openTokenConfig} icon={<Globe size={13} />}>
                  {t("store.empty.learnGithub")}
                </Button>
              )
            }
          />
        </div>
      ) : (
        <>
          {privateItems.length > 0 && (
            <section className="space-y-3">
              <div className="flex flex-wrap items-center justify-between gap-2 px-1 text-[11.5px] text-muted">
                <span className="inline-flex items-center gap-2">
                  <span className="inline-flex items-center gap-1.5 font-medium text-paper/80">
                    <KeyRound size={12} />
                    {t("store.private.title")}
                  </span>
                  <Badge tone="info">{t("store.private.pinned")}</Badge>
                  <span>{t("store.repoCount", { count: privateTotal })}</span>
                </span>
                <span>{downloadsRanked ? t("store.sort.downloads") : t("store.sort.stars")}</span>
              </div>
              <div className="grid gap-3 lg:grid-cols-2">
                {privateItems.map((item) => (
                  <StoreCard
                    key={item.repo}
                    item={item}
                    icon={icons[item.repo]}
                    update={updates[item.repo]}
                    installed={installedRepos.has(item.repo)}
                    inspecting={inspecting === item.repo}
                    disabled={inspecting !== null}
                    progress={
                      installProgress?.kind === "store" && installProgress.repo === item.repo
                        ? installProgress
                        : null
                    }
                    onInspect={inspect}
                    onShowNotes={(update) => setNotesTarget({ item, update })}
                  />
                ))}
              </div>
            </section>
          )}

          <section className="space-y-3">
            <div className="flex flex-wrap items-center justify-between gap-2 px-1 text-[11.5px] text-muted">
              <span>{t("store.public.heading", { count: total })}</span>
              <span className="inline-flex flex-wrap items-center gap-1.5">
                <span>{downloadsRanked ? t("store.sort.downloads") : t("store.sort.stars")}</span>
                <span className="text-muted/50">·</span>
                <span>{t("store.public.disclaimer")}</span>
              </span>
            </div>
            {limited && (
              <div className="px-1 text-[10.5px] text-warn-400/90">
                {t("store.public.limited")}
              </div>
            )}
            {items.length === 0 ? (
              <div className="panel">
                <EmptyState
                  icon={<Store size={25} />}
                  title={t("store.public.emptyTitle")}
                  description={
                    submittedQuery
                      ? t("store.public.emptySearchDescription", { query: submittedQuery })
                      : t("store.public.emptyDescription")
                  }
                  action={
                    submittedQuery ? (
                      <Button
                        variant="secondary"
                        size="sm"
                        onClick={() => {
                          setQuery("");
                          setSubmittedQuery("");
                          void load("", 1);
                        }}
                      >
                        {t("store.empty.viewAll")}
                      </Button>
                    ) : undefined
                  }
                />
              </div>
            ) : (
              <>
                <div className="grid gap-3 lg:grid-cols-2">
                  {items.map((item) => (
                    <StoreCard
                      key={item.repo}
                      item={item}
                      icon={icons[item.repo]}
                      update={updates[item.repo]}
                      installed={installedRepos.has(item.repo)}
                      inspecting={inspecting === item.repo}
                      disabled={inspecting !== null}
                      progress={
                        installProgress?.kind === "store" && installProgress.repo === item.repo
                          ? installProgress
                          : null
                      }
                      onInspect={inspect}
                      onShowNotes={(update) => setNotesTarget({ item, update })}
                    />
                  ))}
                </div>
                <Pagination
                  page={page}
                  totalPages={totalPages}
                  pageSize={pageSize}
                  loading={loading}
                  onChange={goToPage}
                />
              </>
            )}
          </section>
        </>
      )}

      {notesTarget && (
        <ReleaseNotesModal
          name={notesTarget.item.name}
          repo={notesTarget.item.repo}
          update={notesTarget.update}
          onClose={() => setNotesTarget(null)}
          notify={notify}
        />
      )}
    </div>
  );
}

function StoreCard({
  item,
  icon,
  update,
  installed,
  inspecting,
  disabled,
  progress,
  onInspect,
  onShowNotes,
}: {
  item: StoreListing;
  icon?: string;
  update?: StoreUpdate;
  installed: boolean;
  inspecting: boolean;
  disabled: boolean;
  progress: PluginInstallProgressEvent | null;
  onInspect: (repo: string) => void;
  onShowNotes: (update: StoreUpdate) => void;
}) {
  const { t } = useTranslation(["plugins", "common"]);
  const hasUpdate = update?.updateAvailable ?? false;
  const isInstalled = installed || item.installed;
  const hasReleaseNotes = hasUpdate && (update?.releases.length ?? 0) > 0;

  return (
    <div className="panel flex flex-col p-4 transition-colors hover:border-white/[0.12]">
      <div className="flex items-start gap-3.5">
        <div className="grid h-11 w-11 shrink-0 place-items-center overflow-hidden rounded-xl border border-white/[0.08] bg-white/[0.04]">
          {icon ? (
            <img src={icon} alt="" className="h-full w-full object-cover" />
          ) : (
            <Package size={19} className="text-paper/45" />
          )}
        </div>
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
            <span className="truncate font-display text-[13.5px] font-semibold text-paper">{item.name}</span>
            <span className="truncate font-mono text-[10px] text-muted">{item.owner}</span>
            {item.isPrivate && <Badge tone="info">{t("store.private.badge")}</Badge>}
            {isInstalled && (
              <Badge tone={hasUpdate ? "warn" : "ok"}>
                {hasUpdate ? t("store.card.updateAvailable", { tag: update?.latestTag ?? "" }) : t("store.card.installed")}
              </Badge>
            )}
          </div>
          <div className="mt-1 line-clamp-2 min-h-[34px] text-[11.5px] leading-relaxed text-muted">
            {item.description || t("store.card.noDescription")}
          </div>
          {!item.topics.includes("live-recorder-plugin") && (
            <div className="mt-1 text-[10.5px] leading-relaxed text-warn-400/90">
              {t("store.card.missingTopic")}
            </div>
          )}
        </div>
      </div>
      <div className="mt-3 flex flex-wrap items-center gap-x-3 gap-y-1 text-[10.5px] text-muted/80">
        <span className="inline-flex items-center gap-1">
          <span className="text-warn-400">★</span>
          {item.stars}
        </span>
        {item.downloads != null && (
          <span className="inline-flex items-center gap-1" title={t("store.card.downloadsTitle")}>
            <Download size={11} />
            {t("store.card.downloads", { count: item.downloads, value: formatCompactNumber(item.downloads) })}
          </span>
        )}
        {item.updatedAt && <span>{t("store.card.updatedAt", { time: formatRelative(item.updatedAt) })}</span>}
        <span className="truncate font-mono">{item.repo}</span>
        {update?.error && <span className="text-rec-400/80">{t("store.card.updateCheckFailed")}</span>}
      </div>
      <div className="mt-3 flex items-center justify-between border-t border-white/[0.055] pt-2.5">
        <span className="truncate font-mono text-[10.5px] text-muted/60">{item.repo}</span>
        <div className="flex items-center gap-1.5">
          {isInstalled && item.installedVersion && (
            <span className="font-mono text-[10.5px] text-muted">v{item.installedVersion}</span>
          )}
          {hasReleaseNotes && update && (
            <Button
              size="sm"
              variant="ghost"
              onClick={() => onShowNotes(update)}
              icon={<FileText size={12} />}
            >
              {t("store.card.releaseNotes")}
            </Button>
          )}
          <Button
            size="sm"
            variant={hasUpdate ? "primary" : isInstalled ? "ghost" : "secondary"}
            onClick={() => onInspect(item.repo)}
            loading={inspecting}
            disabled={disabled || (isInstalled && !hasUpdate)}
            icon={!hasUpdate && !isInstalled ? <DownloadCloud size={12} /> : undefined}
          >
            {hasUpdate ? t("store.card.update") : isInstalled ? t("store.card.installed") : t("store.card.install")}
          </Button>
        </div>
      </div>
      {inspecting && progress && progress.phase !== "done" && progress.phase !== "error" && (
        <InstallProgressPanel progress={progress} />
      )}
    </div>
  );
}

function pageWindow(page: number, totalPages: number): Array<number | "ellipsis"> {
  if (totalPages <= 7) {
    return Array.from({ length: totalPages }, (_, i) => i + 1);
  }
  const pages = new Set<number>([1, totalPages, page, page - 1, page + 1]);
  if (page <= 3) {
    pages.add(2);
    pages.add(3);
    pages.add(4);
  }
  if (page >= totalPages - 2) {
    pages.add(totalPages - 1);
    pages.add(totalPages - 2);
    pages.add(totalPages - 3);
  }
  const sorted = [...pages].filter((p) => p >= 1 && p <= totalPages).sort((a, b) => a - b);
  const result: Array<number | "ellipsis"> = [];
  let prev = 0;
  for (const p of sorted) {
    if (prev > 0 && p - prev > 1) result.push("ellipsis");
    result.push(p);
    prev = p;
  }
  return result;
}

function Pagination({
  page,
  totalPages,
  pageSize,
  loading,
  onChange,
}: {
  page: number;
  totalPages: number;
  pageSize: number;
  loading: boolean;
  onChange: (page: number) => void;
}) {
  const { t } = useTranslation(["plugins", "common"]);
  if (totalPages <= 0) return null;
  const pages = pageWindow(page, totalPages);
  return (
    <div className="flex flex-wrap items-center justify-between gap-3 border-t border-white/[0.06] px-1 pt-3">
      <span className="text-[11px] text-muted">
        {t("store.pagination.summary", { page, total: totalPages, size: pageSize })}
      </span>
      <div className="flex flex-wrap items-center gap-1.5">
        <Button
          size="sm"
          variant="ghost"
          onClick={() => onChange(page - 1)}
          disabled={loading || page <= 1}
        >
          {t("store.pagination.previous")}
        </Button>
        {pages.map((p, idx) =>
          p === "ellipsis" ? (
            <span key={`ellipsis-${idx}`} className="px-1 text-[11px] text-muted">
              …
            </span>
          ) : (
            <button
              key={p}
              type="button"
              onClick={() => onChange(p)}
              disabled={loading}
              aria-current={p === page ? "page" : undefined}
              className={
                p === page
                  ? "h-7 min-w-7 rounded-md border border-white/15 bg-white/[0.09] px-2 font-mono text-[11px] text-paper disabled:opacity-60"
                  : "h-7 min-w-7 rounded-md border border-transparent px-2 font-mono text-[11px] text-muted transition-colors hover:border-white/10 hover:bg-white/[0.04] hover:text-paper disabled:opacity-60"
              }
            >
              {p}
            </button>
          ),
        )}
        <Button
          size="sm"
          variant="ghost"
          onClick={() => onChange(page + 1)}
          disabled={loading || page >= totalPages}
        >
          {t("store.pagination.next")}
        </Button>
      </div>
    </div>
  );
}

function IconStat({ icon, children }: { icon: React.ReactNode; children: React.ReactNode }) {
  return (
    <span className="inline-flex items-center gap-1.5 text-[11px] text-muted">
      {icon}
      {children}
    </span>
  );
}
