import { useCallback, useEffect, useMemo, useRef, useState } from "react";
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
  FolderInput,
  Globe,
  KeyRound,
  Link2,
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
  PluginIssue,
  StagedPluginInfo,
  StoreListing,
  StoreSearchResult,
  StoreUpdate,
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

type Tab = "installed" | "store" | "local";

interface PluginsPanelProps {
  bootstrap: Bootstrap;
  onRefresh: () => void;
  notify: (kind: "success" | "error" | "info", message: string) => void;
}

export function PluginsPanel({ bootstrap, onRefresh, notify }: PluginsPanelProps) {
  const [tab, setTab] = useState<Tab>("installed");
  const [staged, setStaged] = useState<StagedPluginInfo | null>(null);
  const [toggleBusy, setToggleBusy] = useState<string | null>(null);
  const [reloadBusy, setReloadBusy] = useState<string | null>(null);
  const [removeTarget, setRemoveTarget] = useState<LoadedPluginView | null>(null);
  const [removeBusy, setRemoveBusy] = useState(false);
  const [approveTarget, setApproveTarget] = useState<{ plugin: LoadedPluginView; issue: PluginIssue } | null>(null);
  const [localBusy, setLocalBusy] = useState<"zip" | "folder" | "link" | null>(null);
  const [expanded, setExpanded] = useState<Set<string>>(new Set());

  const plugins = useMemo(() => [...bootstrap.plugins].sort((a, b) => a.order - b.order), [bootstrap.plugins]);
  const enabledCount = plugins.filter((p) => p.enabled && p.loaded).length;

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
        notify("success", `${plugin.name} 已热重载${result.version ? ` · v${result.version}` : ""}`);
      } else {
        notify("info", "插件没有变化");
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
      notify("success", `已卸载 ${removeTarget.name}`);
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
            已安装
            <span className="ml-0.5 rounded-md bg-white/[0.06] px-1.5 text-[10.5px] text-paper/55">{plugins.length}</span>
          </TabButton>
          <TabButton active={tab === "store"} onClick={() => setTab("store")} icon={<Store size={14} />}>
            插件商店
          </TabButton>
          <TabButton active={tab === "local"} onClick={() => setTab("local")} icon={<FolderInput size={14} />}>
            本地安装
          </TabButton>
        </div>
        {tab !== "local" && (
          <Button variant="secondary" size="sm" onClick={() => setTab("local")} icon={<Plus size={14} />}>
            本地安装
          </Button>
        )}
      </div>

      {tab === "installed" && (
        <div className="space-y-3">
          <div className="flex flex-wrap items-center justify-between gap-2 px-1">
            <div className="text-[11.5px] text-muted">
              {enabledCount} 个插件启用 · 解析时按列表顺序尝试，首个成功结果生效
            </div>
            <div className="flex items-center gap-3 text-[11px] text-muted">
              <span className="inline-flex items-center gap-1.5">
                <Zap size={11} className="text-ok-400" />
                修改插件文件会自动热重载
              </span>
            </div>
          </div>
          {plugins.length === 0 ? (
            <div className="panel">
              <EmptyState
                icon={<Package size={26} />}
                title="还没有安装插件"
                description="应用本身不解析任何网站。可以从商店安装社区插件，或加载本地开发中的插件包。"
                action={
                  <div className="flex flex-wrap justify-center gap-2">
                    <Button variant="primary" onClick={() => setTab("store")} icon={<Store size={15} />}>
                      浏览插件商店
                    </Button>
                    <Button variant="secondary" onClick={() => setTab("local")} icon={<FolderInput size={15} />}>
                      本地安装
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
              插件是第三方代码。应用通过 QuickJS 沙箱执行插件，并要求插件声明所需的网络域名；插件无法访问文件、进程或应用内部数据。
              安装前请确认来源可信。卸载插件不会删除已有的录制文件。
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
        />
      )}

      {tab === "local" && (
        <div className="space-y-4">
          <div className="grid gap-3 lg:grid-cols-3">
            <LocalCard
              icon={<Upload size={20} />}
              title="安装 zip 包"
              description="选择插件发布包。压缩包根目录或唯一顶层目录下需包含 live-recorder-plugin.json。"
              actionLabel="选择 zip 文件"
              busy={localBusy === "zip"}
              disabled={localBusy !== null}
              onClick={() => pickLocal("zip")}
            />
            <LocalCard
              icon={<FolderInput size={20} />}
              title="安装本地文件夹"
              description="复制一份已构建好的插件目录到应用插件目录，安装后与来源目录不再关联。"
              actionLabel="选择插件文件夹"
              busy={localBusy === "folder"}
              disabled={localBusy !== null}
              onClick={() => pickLocal("folder")}
            />
            <LocalCard
              icon={<Link2 size={20} />}
              title="链接开发目录"
              description="不复制文件，持续监听目录变化并热重载。适合插件开发；运行 TypeScript 构建工具并输出可用的 JS 入口。"
              actionLabel="选择开发目录"
              busy={localBusy === "link"}
              disabled={localBusy !== null}
              onClick={() => pickLocal("link")}
              accent
            />
          </div>

          <div className="panel p-5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <h3 className="font-display text-[14px] font-semibold text-paper">插件包约定</h3>
              <Badge tone="outline">API v1</Badge>
            </div>
            <div className="mt-3 grid gap-4 sm:grid-cols-2">
              <div>
                <div className="text-[11px] font-medium uppercase tracking-wider text-muted">GitHub 商店收录</div>
                <ul className="mt-2 space-y-1.5 text-[12px] leading-relaxed text-paper/70">
                  <li>
                    · 仓库添加 topic <code className="rounded bg-black/30 px-1 py-0.5 font-mono text-[11px] text-rec-400">live-recorder-plugin</code>
                  </li>
                  <li>
                    · Release 附带 <code className="rounded bg-black/30 px-1 py-0.5 font-mono text-[11px]">live-recorder-plugin.zip</code>
                  </li>
                  <li>· 商店只安装最新 Release 中的资产，不执行仓库脚本</li>
                </ul>
              </div>
              <div>
                <div className="text-[11px] font-medium uppercase tracking-wider text-muted">目录结构</div>
                <pre className="mt-2 overflow-x-auto rounded-xl border border-white/[0.06] bg-black/30 p-3 font-mono text-[11px] leading-relaxed text-paper/65">
{`live-recorder-plugin.json
dist/index.js
icon.png (可选)
README.md (可选)`}
                </pre>
              </div>
            </div>
            <div className="mt-4">
              <div className="mb-2 text-[11px] font-medium uppercase tracking-wider text-muted">清单示例</div>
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
              插件入口必须是打包后的单文件 ESM，导出 <code className="font-mono text-paper/70">resolve(ctx, {"{ url }"})</code>。
              SDK、构建模板和完整 API 文档见仓库 <code className="font-mono text-paper/70">docs/plugin-api.md</code> 与{" "}
              <code className="font-mono text-paper/70">packages/plugin-sdk</code>。
            </p>
          </div>
        </div>
      )}

      <InstallConfirmModal
        staged={staged}
        onClose={(installed) => {
          setStaged(null);
          if (installed) {
            notify("success", "插件已安装并热加载，无需重启应用");
            onRefresh();
            setTab("installed");
          }
        }}
        onError={(message) => notify("error", message)}
      />

      <ConfirmDialog
        open={removeTarget !== null}
        title="卸载插件？"
        message={
          <span>
            将停用并删除「{removeTarget?.name}」的插件文件。
            {removeTarget?.source.kind === "linked"
              ? "开发链接模式只解除关联，不会删除你的原始目录。"
              : ""}
            正在进行的录制不会中断，已有视频文件不受影响。
          </span>
        }
        confirmLabel="卸载插件"
        danger
        busy={removeBusy}
        onCancel={() => setRemoveTarget(null)}
        onConfirm={remove}
      />

      <ConfirmDialog
        open={approveTarget !== null}
        title="确认新的网络权限"
        message={
          <div className="space-y-2">
            <p>插件「{approveTarget?.plugin.name}」的新版本请求访问以下新域名。确认后将热重载并启用新版本。</p>
            <div className="flex flex-wrap gap-1.5">
              {approveTarget?.issue.pendingNetwork.map((d) => (
                <span key={d} className="rounded-lg border border-warn-400/25 bg-warn-400/[0.07] px-2 py-1 font-mono text-[11px] text-warn-400">
                  {d}
                </span>
              ))}
            </div>
          </div>
        }
        confirmLabel="确认并热重载"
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
              {!plugin.loaded && <Badge tone="warn">未加载</Badge>}
              {pending && <Badge tone="warn">待确认权限</Badge>}
            </div>
            <div className="mt-2 line-clamp-2 text-[11.5px] leading-relaxed text-muted">
              {plugin.description || "这个插件没有提供说明。"}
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
                  {plugin.networkPermissions.length} 个域名
                </span>
              )}
            </div>
            <div className="flex shrink-0 items-center gap-2">
              <span className="text-[11px] text-muted">{plugin.enabled ? "已启用" : "已停用"}</span>
              <Toggle checked={plugin.enabled} onChange={onToggle} disabled={toggleBusy} label={`启用 ${plugin.name}`} />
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
                      <summary className="cursor-pointer text-[11px] text-muted hover:text-paper/75">详情</summary>
                      <pre className="selectable mt-1.5 max-h-40 overflow-auto whitespace-pre-wrap rounded bg-black/30 p-2.5 font-mono text-[10.5px] text-paper/55">
                        {plugin.issue.details}
                      </pre>
                    </details>
                  )}
                  <div className="mt-2 flex gap-2">
                    {pending ? (
                      <Button size="sm" variant="secondary" onClick={onApprovePermissions}>
                        确认权限并热重载
                      </Button>
                    ) : (
                      <Button size="sm" variant="secondary" onClick={onReload} loading={reloadBusy}>
                        重新加载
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
              {expanded ? "收起详细信息" : "权限与来源"}
              <span className="ml-1 font-mono text-[10px] text-muted/60">gen {plugin.generation || "—"}</span>
            </button>
            <div className="flex items-center gap-1">
              <Button size="sm" variant="ghost" onClick={onMoveUp} disabled={first} aria-label="上移插件" title="提高解析优先级">
                <ArrowUp size={13} />
              </Button>
              <Button size="sm" variant="ghost" onClick={onMoveDown} disabled={last} aria-label="下移插件" title="降低解析优先级">
                <ArrowDown size={13} />
              </Button>
              <Button
                size="sm"
                variant="ghost"
                onClick={onReload}
                loading={reloadBusy}
                icon={!reloadBusy ? <RefreshCw size={12} /> : undefined}
                title="从磁盘热重载"
              >
                重载
              </Button>
              <Button
                size="sm"
                variant="ghost"
                onClick={onRemove}
                icon={<Trash2 size={12} />}
                className="text-muted hover:bg-rec-500/10 hover:text-rec-400"
              >
                卸载
              </Button>
            </div>
          </div>

          {expanded && (
            <div className="mt-3 grid gap-3 rounded-xl border border-white/[0.055] bg-black/15 p-3 sm:grid-cols-2">
              <div>
                <div className="text-[10.5px] uppercase tracking-wider text-muted">已授权域名</div>
                <div className="mt-1.5 space-y-1">
                  {plugin.networkPermissions.length === 0 ? (
                    <span className="text-[11.5px] text-muted">无网络权限</span>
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
                <div className="text-[10.5px] uppercase tracking-wider text-muted">来源</div>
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
                  <div>插件 id：<span className="font-mono">{plugin.id}</span></div>
                </div>
              </div>
              {plugin.matchPatterns.length > 0 && (
                <div className="sm:col-span-2">
                  <div className="text-[10.5px] uppercase tracking-wider text-muted">全部匹配规则</div>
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
}: {
  bootstrap: Bootstrap;
  notify: (kind: "success" | "error" | "info", message: string) => void;
  onRefresh: () => void;
  setStaged: (s: StagedPluginInfo | null) => void;
}) {
  const [query, setQuery] = useState("");
  const [submittedQuery, setSubmittedQuery] = useState("");
  const [loading, setLoading] = useState(true);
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
  const [checking, setChecking] = useState(false);
  const [token, setToken] = useState("");
  const [showToken, setShowToken] = useState(false);
  const [tokenSaved, setTokenSaved] = useState(bootstrap.githubTokenSet);
  const [savingToken, setSavingToken] = useState(false);
  const [tokenOpen, setTokenOpen] = useState(!bootstrap.githubTokenSet);
  const tokenInputRef = useRef<HTMLInputElement | null>(null);
  const requestSeq = useRef(0);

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

  const load = useCallback(
    async (q: string, nextPage: number, options?: { force?: boolean }) => {
      const seq = ++requestSeq.current;
      const force = options?.force ?? false;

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
          if (seq === requestSeq.current) applyResult(fresh);
        } catch {
          // Keep showing cached data without surfacing background refresh errors.
        }
        return;
      }

      setLoading(true);
      setError(null);
      try {
        const result = await api.storeSearch(q, nextPage, force);
        if (seq !== requestSeq.current) return;
        applyResult(result);
      } catch (e) {
        if (seq !== requestSeq.current) return;
        setError(normalizeError(e));
        clearResult();
      } finally {
        if (seq === requestSeq.current) setLoading(false);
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
      notify("success", hasToken ? "GitHub Token 已保存" : "已清除 GitHub Token");
      onRefresh();
      // The token changes which private repositories GitHub returns and enables
      // download-count ranking; drop cached/visible results and refresh from page 1.
      clearResult();
      setError(null);
      setLoading(true);
      await load(submittedQuery, 1, { force: true });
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
    try {
      const result = await api.storeCheckUpdates();
      const map: Record<string, StoreUpdate> = {};
      for (const u of result) map[u.repo] = u;
      setUpdates(map);
      const count = result.filter((u) => u.updateAvailable).length;
      const failures = result.filter((u) => u.error);
      if (count > 0) notify("success", `发现 ${count} 个插件可更新`);
      else if (failures.length > 0) notify("error", failures[0].error ?? "检查更新失败");
      else notify("info", "已安装插件都是最新版本");
    } catch (e) {
      notify("error", normalizeError(e).message);
    } finally {
      setChecking(false);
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
              placeholder="搜索插件名称、说明，或粘贴 owner/repo / GitHub 仓库网址"
              className="input-base h-10 pl-9"
              spellCheck={false}
            />
          </div>
          <Button type="submit" variant="primary" loading={loading} icon={!loading ? <Search size={14} /> : undefined}>
            搜索
          </Button>
          <Button
            type="button"
            variant="secondary"
            onClick={checkUpdates}
            loading={checking}
            icon={!checking ? <RefreshCw size={14} /> : undefined}
          >
            检查更新
          </Button>
        </form>
        <div className="mt-2.5 flex flex-wrap items-center gap-x-4 gap-y-1 text-[11px] text-muted">
          <span className="inline-flex items-center gap-1.5">
            <Globe size={11} />
            数据来自 GitHub topic：<code className="font-mono text-paper/60">live-recorder-plugin</code>
          </span>
          <span>安装使用最新 Release 的 {`live-recorder-plugin.zip`}</span>
          {!bootstrap.githubTokenSet && (
            <button
              type="button"
              onClick={openTokenConfig}
              className="text-paper/55 underline decoration-white/15 underline-offset-2 hover:text-paper"
            >
              遇到限流？配置 GitHub Token（私有仓库与按下载数排序）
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
                GitHub Token（可选）
                {tokenSaved && <Badge tone="ok">已保存</Badge>}
              </div>
              <div className="mt-0.5 text-[11px] leading-relaxed text-muted">
                公开仓库无需 Token；私有仓库需要 Token 对该仓库有读取权限（classic PAT 需 repo scope；fine-grained PAT 需授权该仓库并授予 Contents: Read）。私有仓库同样需要添加 topic <code className="font-mono text-paper/65">live-recorder-plugin</code> 并发布包含 <code className="font-mono text-paper/65">live-recorder-plugin.zip</code> 的 Release 才会出现在搜索结果中；未加 topic 的私有仓库可直接粘贴 owner/repo。有 Token 时按 Release 资产累计下载数与 Star 排序，无 Token 时按 Star 排序。Token 保存在 Windows 凭据管理器，不写入配置文件；仅发送给 GitHub API，不会转发给插件。
              </div>
            </div>
          </div>
          <Button size="sm" variant="ghost" onClick={() => setTokenOpen((v) => !v)}>
            {tokenOpen ? "收起" : tokenSaved ? "更换 Token" : "配置 Token"}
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
                  placeholder={tokenSaved ? "已保存 Token，输入新值可替换" : "ghp_… 或 github_pat_…"}
                  className="input-base pr-10 font-mono text-[12px]"
                  spellCheck={false}
                  autoComplete="off"
                />
                <button
                  type="button"
                  onClick={() => setShowToken((v) => !v)}
                  className="absolute right-2.5 top-1/2 -translate-y-1/2 text-muted transition-colors hover:text-paper"
                  aria-label={showToken ? "隐藏 Token" : "显示 Token"}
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
                保存 Token
              </Button>
              {tokenSaved && (
                <Button
                  variant="ghost"
                  onClick={() => saveToken(true)}
                  disabled={savingToken}
                  icon={<Trash2 size={13} />}
                >
                  清除
                </Button>
              )}
            </div>
            <p className="mt-2 text-[11px] leading-relaxed text-muted">
              商店只下载 Release 资产，不会执行仓库中的构建脚本；公开仓库可直接下载，私有仓库需使用 GitHub API 资产端点授权下载。遇到“API 触发限流”或权限不足时可以检查或更换 Token。
            </p>
          </div>
        )}
      </div>

      {installError && (
        <div className="panel p-4">
          <ErrorPanel
            title="插件下载或更新失败"
            message={installError.message}
            details={installError.details}
            code={installError.code}
            action={
              <>
                <Button size="sm" variant="secondary" onClick={retryInstall} disabled={inspecting !== null}>
                  重试
                </Button>
                {(installError.code === "GITHUB_AUTH" ||
                  installError.code === "GITHUB_FORBIDDEN" ||
                  installError.code === "GITHUB_NOT_FOUND" ||
                  installError.code === "STORE_DOWNLOAD") && (
                  <Button size="sm" variant="ghost" onClick={openTokenConfig}>
                    配置 Token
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
            title="无法加载插件商店"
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
                  重试
                </Button>
                {(error.code === "GITHUB_RATE_LIMIT" ||
                  error.code === "GITHUB_AUTH" ||
                  error.code === "GITHUB_FORBIDDEN" ||
                  error.code === "GITHUB_NOT_FOUND") && (
                  <Button size="sm" variant="ghost" onClick={openTokenConfig}>
                    配置 Token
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
            title={submittedQuery ? "没有找到匹配的插件" : "商店还没有收录插件"}
            description={
              submittedQuery
                ? `没有仓库同时匹配“${submittedQuery}”与 topic live-recorder-plugin。私有仓库同样需要添加该 topic 并发布 Release，配置有读取权限的 Token 后才会出现在搜索结果中；也可以直接粘贴 owner/repo 或仓库网址检查。`
                : "当一个 GitHub 仓库添加 live-recorder-plugin topic 并在 Release 中附带 live-recorder-plugin.zip 后，就会出现在这里。私有仓库也需要 topic 与 Release，并配置有读取权限的 Token；未加 topic 的仓库可直接粘贴 owner/repo 或仓库网址安装。"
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
                  查看全部
                </Button>
              ) : (
                <Button variant="secondary" size="sm" onClick={openTokenConfig} icon={<Globe size={13} />}>
                  了解 GitHub 配置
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
                    私有仓库
                  </span>
                  <Badge tone="info">置顶</Badge>
                  <span>{privateTotal} 个</span>
                </span>
                <span>{downloadsRanked ? "按下载数与 Star 排序" : "按 Star 排序"}</span>
              </div>
              <div className="grid gap-3 lg:grid-cols-2">
                {privateItems.map((item) => (
                  <StoreCard
                    key={item.repo}
                    item={item}
                    update={updates[item.repo]}
                    installed={installedRepos.has(item.repo)}
                    inspecting={inspecting === item.repo}
                    disabled={inspecting !== null}
                    onInspect={inspect}
                  />
                ))}
              </div>
            </section>
          )}

          <section className="space-y-3">
            <div className="flex flex-wrap items-center justify-between gap-2 px-1 text-[11.5px] text-muted">
              <span>公开仓库 · {total} 个</span>
              <span className="inline-flex flex-wrap items-center gap-1.5">
                <span>{downloadsRanked ? "按下载数与 Star 排序" : "按 Star 排序"}</span>
                <span className="text-muted/50">·</span>
                <span>第三方插件 · 安装前请确认来源与权限</span>
              </span>
            </div>
            {limited && (
              <div className="px-1 text-[10.5px] text-warn-400/90">
                GitHub 返回的结果较多，当前仅对前 100 个仓库排序并分页。
              </div>
            )}
            {items.length === 0 ? (
              <div className="panel">
                <EmptyState
                  icon={<Store size={25} />}
                  title="没有匹配的公开仓库"
                  description={
                    submittedQuery
                      ? `没有公开仓库同时匹配“${submittedQuery}”与 topic live-recorder-plugin。可以查看全部公开仓库，或直接粘贴 owner/repo / 仓库网址。`
                      : "当前没有可展示的公开插件仓库。"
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
                        查看全部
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
                      update={updates[item.repo]}
                      installed={installedRepos.has(item.repo)}
                      inspecting={inspecting === item.repo}
                      disabled={inspecting !== null}
                      onInspect={inspect}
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
    </div>
  );
}

function StoreCard({
  item,
  update,
  installed,
  inspecting,
  disabled,
  onInspect,
}: {
  item: StoreListing;
  update?: StoreUpdate;
  installed: boolean;
  inspecting: boolean;
  disabled: boolean;
  onInspect: (repo: string) => void;
}) {
  const hasUpdate = update?.updateAvailable ?? false;
  const isInstalled = installed || item.installed;

  return (
    <div className="panel flex flex-col p-4 transition-colors hover:border-white/[0.12]">
      <div className="flex items-start gap-3.5">
        <div className="grid h-11 w-11 shrink-0 place-items-center overflow-hidden rounded-xl border border-white/[0.08] bg-white/[0.04]">
          {item.avatarUrl ? (
            <img src={item.avatarUrl} alt="" className="h-full w-full object-cover" />
          ) : (
            <Package size={19} className="text-paper/45" />
          )}
        </div>
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
            <span className="truncate font-display text-[13.5px] font-semibold text-paper">{item.name}</span>
            <span className="truncate font-mono text-[10px] text-muted">{item.owner}</span>
            {item.isPrivate && <Badge tone="info">私有仓库</Badge>}
            {isInstalled && (
              <Badge tone={hasUpdate ? "warn" : "ok"}>
                {hasUpdate ? `可更新 ${update?.latestTag ?? ""}` : "已安装"}
              </Badge>
            )}
          </div>
          <div className="mt-1 line-clamp-2 min-h-[34px] text-[11.5px] leading-relaxed text-muted">
            {item.description || "这个仓库还没有填写说明。"}
          </div>
          {!item.topics.includes("live-recorder-plugin") && (
            <div className="mt-1 text-[10.5px] leading-relaxed text-warn-400/90">
              未添加 topic live-recorder-plugin，不会出现在商店搜索结果中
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
          <span className="inline-flex items-center gap-1" title="插件 Release 资产累计下载数">
            <Download size={11} />
            下载 {formatCompactNumber(item.downloads)}
          </span>
        )}
        {item.updatedAt && <span>更新于 {formatRelative(item.updatedAt)}</span>}
        <span className="truncate font-mono">{item.repo}</span>
        {update?.error && <span className="text-rec-400/80">检查更新失败</span>}
      </div>
      <div className="mt-3 flex items-center justify-between border-t border-white/[0.055] pt-2.5">
        <span className="truncate font-mono text-[10.5px] text-muted/60">{item.repo}</span>
        <div className="flex items-center gap-1.5">
          {isInstalled && item.installedVersion && (
            <span className="font-mono text-[10.5px] text-muted">v{item.installedVersion}</span>
          )}
          <Button
            size="sm"
            variant={hasUpdate ? "primary" : isInstalled ? "ghost" : "secondary"}
            onClick={() => onInspect(item.repo)}
            loading={inspecting}
            disabled={disabled || (isInstalled && !hasUpdate)}
            icon={!hasUpdate && !isInstalled ? <DownloadCloud size={12} /> : undefined}
          >
            {hasUpdate ? "更新" : isInstalled ? "已安装" : "安装"}
          </Button>
        </div>
      </div>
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
  if (totalPages <= 0) return null;
  const pages = pageWindow(page, totalPages);
  return (
    <div className="flex flex-wrap items-center justify-between gap-3 border-t border-white/[0.06] px-1 pt-3">
      <span className="text-[11px] text-muted">
        第 {page} / {totalPages} 页 · 每页 {pageSize} 个
      </span>
      <div className="flex flex-wrap items-center gap-1.5">
        <Button
          size="sm"
          variant="ghost"
          onClick={() => onChange(page - 1)}
          disabled={loading || page <= 1}
        >
          上一页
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
          下一页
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
