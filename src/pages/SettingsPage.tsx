import { useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  CheckCircle2,
  ChevronRight,
  Cpu,
  DownloadCloud,
  ExternalLink,
  FolderOpen,
  Info,
  Loader2,
  Puzzle,
  RefreshCw,
  Save,
  ShieldCheck,
  SlidersHorizontal,
  Sparkles,
  Terminal,
  Upload,
  Zap,
} from "lucide-react";
import type {
  AppErrorShape,
  Bootstrap,
  FfmpegDownloadEvent,
  FfmpegStatus,
  FfmpegUpdateInfo,
  Settings,
  SettingsTab,
} from "../lib/types";
import { api, normalizeError } from "../lib/ipc";
import { formatBytes, renderTemplatePreview } from "../lib/format";
import {
  Badge,
  Button,
  ErrorPanel,
  Field,
  Notice,
  PageHeader,
  Spinner,
  Toggle,
} from "../components/ui";
import { PluginsPanel } from "./PluginsPanel";
import { MouflonKeysCard } from "../components/MouflonKeysCard";

interface SettingsPageProps {
  bootstrap: Bootstrap;
  tab: SettingsTab;
  onTabChange: (tab: SettingsTab) => void;
  onRefresh: () => void;
  notify: (kind: "success" | "error" | "info", message: string) => void;
}

export function SettingsPage({
  bootstrap,
  tab,
  onTabChange,
  onRefresh,
  notify,
}: SettingsPageProps) {
  const [draft, setDraft] = useState<Settings>({ ...bootstrap.settings });
  const initial = useRef(JSON.stringify(bootstrap.settings));
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<AppErrorShape | null>(null);
  const [ffmpegStatus, setFfmpegStatus] = useState<FfmpegStatus>(bootstrap.ffmpeg);
  const [updateInfo, setUpdateInfo] = useState<FfmpegUpdateInfo | null>(null);
  const [checkingUpdate, setCheckingUpdate] = useState(false);
  const [updateError, setUpdateError] = useState<string | null>(null);
  const [downloading, setDownloading] = useState(false);
  const [progress, setProgress] = useState<FfmpegDownloadEvent | null>(null);
  const [customPath, setCustomPath] = useState(bootstrap.settings.ffmpegCustomPath ?? "");
  const [applyingCustom, setApplyingCustom] = useState(false);
  const [redetecting, setRedetecting] = useState(false);
  const dirty = JSON.stringify(draft) !== initial.current;

  useEffect(() => {
    const unlistenPromise = listen<FfmpegDownloadEvent>("ffmpeg://download", (event) => {
      setProgress(event.payload);
    });
    return () => {
      unlistenPromise.then((unlisten) => unlisten()).catch(() => undefined);
    };
  }, []);

  const set = <K extends keyof Settings>(key: K, value: Settings[K]) => {
    setDraft((prev) => ({ ...prev, [key]: value }));
    setSaveError(null);
  };

  const save = async () => {
    setSaving(true);
    setSaveError(null);
    try {
      const saved = await api.saveSettings(draft);
      setDraft({ ...saved });
      initial.current = JSON.stringify(saved);
      notify("success", "设置已保存");
      onRefresh();
    } catch (e) {
      const err = normalizeError(e);
      setSaveError(err);
      notify("error", err.message);
    } finally {
      setSaving(false);
    }
  };

  const pickOutput = async () => {
    try {
      const dir = await api.pickOutputDir();
      if (dir) set("outputDir", dir);
    } catch (e) {
      notify("error", normalizeError(e).message);
    }
  };

  const redetect = async () => {
    setRedetecting(true);
    try {
      const status = await api.ffmpegRedetect();
      setFfmpegStatus(status);
      notify(status.available ? "success" : "error", status.message ?? "已重新检测 ffmpeg");
      onRefresh();
    } catch (e) {
      notify("error", normalizeError(e).message);
    } finally {
      setRedetecting(false);
    }
  };

  const pickFfmpeg = async () => {
    try {
      const path = await api.pickFfmpegFile();
      if (path) setCustomPath(path);
    } catch (e) {
      notify("error", normalizeError(e).message);
    }
  };

  const applyCustomPath = async () => {
    setApplyingCustom(true);
    setUpdateError(null);
    try {
      const status = await api.ffmpegSetCustomPath(customPath.trim() || null);
      setFfmpegStatus(status);
      const cleaned = customPath.trim() || null;
      set("ffmpegCustomPath", cleaned);
      if (status.source === "custom") {
        notify("success", "已使用自定义 ffmpeg");
      } else if (cleaned) {
        notify("info", "未识别该路径，已回退到其他检测结果");
      } else {
        notify("success", "已清除自定义路径");
      }
      onRefresh();
    } catch (e) {
      notify("error", normalizeError(e).message);
    } finally {
      setApplyingCustom(false);
    }
  };

  const checkUpdate = async () => {
    setCheckingUpdate(true);
    setUpdateError(null);
    try {
      const info = await api.ffmpegCheckUpdate();
      setUpdateInfo(info);
      notify(info.updateAvailable ? "success" : "info", info.updateAvailable ? `发现 ffmpeg ${info.latestTag}` : "已安装最新 ffmpeg");
    } catch (e) {
      const err = normalizeError(e);
      setUpdateError(err.message);
    } finally {
      setCheckingUpdate(false);
    }
  };

  const downloadUpdate = async () => {
    setDownloading(true);
    setProgress({ phase: "starting", downloaded: 0, total: 0 });
    setUpdateError(null);
    try {
      const status = await api.ffmpegDownloadUpdate();
      setFfmpegStatus(status);
      if (status.activeManaged) {
        setDraft((prev) => ({ ...prev, activeManagedFfmpeg: status.activeManaged ?? prev.activeManagedFfmpeg }));
      }
      setUpdateInfo(null);
      notify("success", "ffmpeg 已安装并切换，新的录制会使用新版本");
      onRefresh();
    } catch (e) {
      const err = normalizeError(e);
      setUpdateError(err.message);
      notify("error", err.message);
    } finally {
      setDownloading(false);
    }
  };

  const useManaged = async (version: string) => {
    try {
      const status = await api.ffmpegUseVersion(version);
      setFfmpegStatus(status);
      setDraft((prev) => ({ ...prev, activeManagedFfmpeg: version }));
      notify("success", `已切换到 ffmpeg ${version}`);
      onRefresh();
    } catch (e) {
      notify("error", normalizeError(e).message);
    }
  };

  const sourceLabel = useMemo(() => {
    switch (ffmpegStatus.source) {
      case "managed":
        return "应用下载版本";
      case "custom":
        return "自定义路径";
      case "system":
        return "系统安装";
      default:
        return "未检测到";
    }
  }, [ffmpegStatus.source]);

  return (
    <div className="mx-auto max-w-[1100px] pb-24">
      <PageHeader
        eyebrow="Preferences"
        title="设置"
        description={
          tab === "general"
            ? "录制引擎、后台行为与常规选项。修改后点击右上角保存。"
            : "安装、更新与管理解析插件。修改插件后自动热重载，无需重启。"
        }
        actions={
          tab === "general" ? (
            <Button
              variant={dirty ? "primary" : "secondary"}
              onClick={save}
              loading={saving}
              disabled={!dirty && !saving}
              icon={!saving ? <Save size={15} /> : undefined}
            >
              {dirty ? "保存更改" : "已保存"}
            </Button>
          ) : undefined
        }
      />

      <div className="mb-5 flex w-fit items-center gap-1 rounded-xl border border-white/[0.07] bg-black/20 p-1">
        <SettingsTabButton
          active={tab === "general"}
          onClick={() => onTabChange("general")}
          icon={<SlidersHorizontal size={14} />}
        >
          通用
          {dirty && <span className="ml-0.5 h-1.5 w-1.5 rounded-full bg-rec-400" title="有未保存修改" />}
        </SettingsTabButton>
        <SettingsTabButton
          active={tab === "plugins"}
          onClick={() => onTabChange("plugins")}
          icon={<Puzzle size={14} />}
        >
          插件
          <span className="ml-0.5 rounded-md bg-white/[0.06] px-1.5 font-mono text-[10.5px] text-paper/55">
            {bootstrap.plugins.length}
          </span>
        </SettingsTabButton>
      </div>

      {tab === "general" && saveError && (
        <div className="mb-4">
          <ErrorPanel title="设置保存失败" message={saveError.message} details={saveError.details} code={saveError.code} />
        </div>
      )}

      {tab === "general" ? (
      <div className="space-y-5">
        <SettingsCard title="录制" icon={<Terminal size={16} />} description="输出位置、文件命名与录制行为。">
          <div className="space-y-5">
            <Field
              label="输出目录"
              hint="录制完成后合成文件保存到这里。正在进行的任务会沿用启动时的目录设置。"
            >
              <div className="flex flex-col gap-2 sm:flex-row">
                <input
                  value={draft.outputDir}
                  onChange={(e) => set("outputDir", e.target.value)}
                  className="input-base flex-1 font-mono text-[12px]"
                  spellCheck={false}
                />
                <Button variant="secondary" onClick={pickOutput} icon={<FolderOpen size={14} />}>
                  浏览
                </Button>
              </div>
            </Field>

            <div className="grid gap-5 sm:grid-cols-2">
              <Field
                label="文件名模板"
                hint={
                  <span>
                    可用变量：{"{date} {time} {datetime} {title} {author} {quality} {plugin}"}
                  </span>
                }
              >
                <input
                  value={draft.filenameTemplate}
                  onChange={(e) => set("filenameTemplate", e.target.value)}
                  className="input-base font-mono text-[12px]"
                  spellCheck={false}
                />
                <div className="mt-2 truncate rounded-lg border border-white/[0.06] bg-black/20 px-2.5 py-1.5 font-mono text-[10.5px] text-paper/45">
                  {renderTemplatePreview(draft.filenameTemplate || "{date}-{time}-{title}")} .mp4
                </div>
              </Field>
              <div className="grid grid-cols-2 gap-3">
                <Field label="同时录制上限">
                  <select
                    value={draft.maxConcurrent}
                    onChange={(e) => set("maxConcurrent", Number(e.target.value))}
                    className="input-base h-10"
                  >
                    {[1, 2, 3, 4, 5, 6].map((n) => (
                      <option key={n} value={n}>
                        {n} 个任务
                      </option>
                    ))}
                  </select>
                </Field>
                <Field label="分片时长">
                  <select
                    value={draft.segmentSeconds}
                    onChange={(e) => set("segmentSeconds", Number(e.target.value))}
                    className="input-base h-10"
                  >
                    {[2, 3, 4, 5, 6, 8, 10].map((n) => (
                      <option key={n} value={n}>
                        {n} 秒
                      </option>
                    ))}
                  </select>
                </Field>
              </div>
            </div>

            <div className="hairline" />
            <SettingRow
              title="断线自动重连"
              description="直播流中断时，使用当前插件快照重新解析地址，最多自动重连 3 次，并继续写入同一次录制。"
              checked={draft.autoReconnect}
              onChange={(v) => set("autoReconnect", v)}
            />
          </div>
        </SettingsCard>

        <SettingsCard
          title="网络代理"
          icon={<Terminal size={16} />}
          description="插件解析、插件商店、ffmpeg 下载与录制拉流使用的 HTTP 代理。"
        >
          <Field
            label="代理地址（可选）"
            hint="填写 HTTP 代理 URL（例如 http://127.0.0.1:7897）。留空则直连或使用系统代理；只对保存后的新解析和新录制生效。"
          >
            <input
              value={draft.proxy ?? ""}
              onChange={(e) => set("proxy", e.target.value)}
              placeholder="http://127.0.0.1:7897"
              className="input-base flex-1 font-mono text-[12px]"
              spellCheck={false}
            />
          </Field>
        </SettingsCard>

        <SettingsCard title="后台与通知" icon={<Zap size={16} />} description="关闭窗口后的行为与系统集成。">
          <div className="divide-y divide-white/[0.055]">
            <SettingRow
              title="关闭窗口时最小化到托盘"
              description="录制、预览和插件热重载都在后台继续。有活动任务时，从托盘退出会先停止并保存。"
              checked={draft.closeToTray}
              onChange={(v) => set("closeToTray", v)}
            />
            <SettingRow
              title="开机自动启动"
              description="登录 Windows 后自动启动 Live Recorder（以最小化方式进入托盘）。"
              checked={draft.autostart}
              onChange={(v) => set("autostart", v)}
            />
            <SettingRow
              title="启动时隐藏到托盘"
              description="手动启动应用时也不显示主窗口，可随时从托盘恢复。"
              checked={draft.startMinimized}
              onChange={(v) => set("startMinimized", v)}
            />
            <SettingRow
              title="录制完成或中断时通知"
              description="通过系统通知提示合成结果；点击通知可回到应用。"
              checked={draft.notifications}
              onChange={(v) => set("notifications", v)}
            />
            <SettingRow
              title="录制期间防止系统休眠"
              description="有活动录制时阻止系统进入睡眠，避免直播源中断。"
              checked={draft.preventSleep}
              onChange={(v) => set("preventSleep", v)}
            />
          </div>
        </SettingsCard>

        <SettingsCard
          title="录制引擎 · ffmpeg"
          icon={<Cpu size={16} />}
          description="应用不内置 ffmpeg。可检测系统安装，或下载由应用管理的版本。"
        >
          <div className="rounded-xl border border-white/[0.07] bg-black/20 p-4">
            <div className="flex flex-wrap items-start justify-between gap-3">
              <div className="flex items-start gap-3">
                <div
                  className={
                    "grid h-10 w-10 shrink-0 place-items-center rounded-xl border " +
                    (ffmpegStatus.available
                      ? "border-ok-500/20 bg-ok-500/[0.07] text-ok-400"
                      : "border-warn-400/20 bg-warn-400/[0.07] text-warn-400")
                  }
                >
                  {ffmpegStatus.available ? <CheckCircle2 size={18} /> : <Info size={18} />}
                </div>
                <div className="min-w-0">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="font-display text-[14px] font-semibold text-paper">
                      {ffmpegStatus.available ? "ffmpeg 可用" : "未找到 ffmpeg"}
                    </span>
                    <Badge tone={ffmpegStatus.available ? "ok" : "warn"}>{sourceLabel}</Badge>
                  </div>
                  <div className="mt-1 text-[11.5px] text-muted">
                    {ffmpegStatus.available ? (
                      <>
                        版本 <span className="font-mono text-paper/70">{ffmpegStatus.version}</span>
                        {ffmpegStatus.activeManaged ? ` · 管理版本 ${ffmpegStatus.activeManaged}` : ""}
                      </>
                    ) : (
                      ffmpegStatus.message || "请下载或指定 ffmpeg 路径后开始录制"
                    )}
                  </div>
                  {ffmpegStatus.ffmpegPath && (
                    <div className="mt-1 truncate font-mono text-[10.5px] text-muted/70" title={ffmpegStatus.ffmpegPath}>
                      {ffmpegStatus.ffmpegPath}
                    </div>
                  )}
                </div>
              </div>
              <div className="flex flex-wrap items-center gap-2">
                <Button size="sm" variant="secondary" onClick={redetect} loading={redetecting} icon={!redetecting ? <RefreshCw size={12} /> : undefined}>
                  重新检测
                </Button>
                <Button
                  size="sm"
                  variant={updateInfo?.updateAvailable ? "primary" : "secondary"}
                  onClick={checkUpdate}
                  loading={checkingUpdate}
                  icon={!checkingUpdate ? <DownloadCloud size={12} /> : undefined}
                >
                  检查更新
                </Button>
              </div>
            </div>

            {updateError && (
              <div className="mt-3">
                <ErrorPanel message={updateError} compact />
              </div>
            )}

            {updateInfo && (
              <div className="mt-3 rounded-xl border border-info-400/20 bg-info-400/[0.05] p-3.5">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div>
                    <div className="text-[12.5px] font-medium text-paper/90">
                      {updateInfo.updateAvailable
                        ? `可安装 ffmpeg ${updateInfo.latestTag}`
                        : `ffmpeg ${updateInfo.latestTag} 已安装`}
                    </div>
                    <div className="mt-0.5 font-mono text-[10.5px] text-muted">
                      {updateInfo.assetName} · {formatBytes(updateInfo.assetSize)}
                    </div>
                  </div>
                  {updateInfo.updateAvailable ? (
                    <Button size="sm" variant="primary" onClick={downloadUpdate} loading={downloading} icon={!downloading ? <DownloadCloud size={12} /> : undefined}>
                      下载并安装
                    </Button>
                  ) : (
                    <Badge tone="ok">最新</Badge>
                  )}
                </div>
                <p className="mt-2 text-[11px] leading-relaxed text-muted">
                  来源：GyanD/codexffmpeg essentials build。下载后校验 SHA-256，按版本并存安装；运行中的录制继续使用旧版本。
                </p>
              </div>
            )}

            {downloading && progress && (
              <div className="mt-3 rounded-xl border border-white/[0.07] bg-black/20 p-3.5">
                <div className="flex items-center justify-between gap-2 text-[11.5px]">
                  <span className="inline-flex items-center gap-2 text-paper/75">
                    {progress.phase === "starting" ? <Spinner size={13} /> : <DownloadCloud size={13} className="text-info-400" />}
                    {progress.phase === "starting"
                      ? "正在准备下载…"
                      : progress.phase === "done"
                        ? "安装完成"
                        : progress.phase === "error"
                          ? "下载失败"
                          : "正在下载 ffmpeg…"}
                  </span>
                  <span className="font-mono text-[10.5px] text-muted">
                    {progress.total > 0 ? `${formatBytes(progress.downloaded)} / ${formatBytes(progress.total)}` : ""}
                  </span>
                </div>
                <div className="mt-2 h-1.5 overflow-hidden rounded-full bg-white/[0.07]">
                  <div
                    className="h-full rounded-full bg-info-400 transition-[width] duration-300"
                    style={{
                      width: `${progress.total > 0 ? Math.min(100, Math.max(2, (progress.downloaded / progress.total) * 100)) : 5}%`,
                    }}
                  />
                </div>
                {progress.phase === "error" && progress.error && (
                  <div className="mt-2 text-[11px] text-rec-400">{progress.error}</div>
                )}
              </div>
            )}

            {downloading && !progress?.total && (
              <div className="mt-2 text-[11px] text-muted">下载包约 100+ MB，请保持网络连接。</div>
            )}
          </div>

          <div className="mt-4">
            <Field
              label="自定义 ffmpeg 路径"
              hint="可填写 ffmpeg 可执行文件或其所在目录（需同目录存在 ffprobe）。留空则恢复自动检测。"
            >
              <div className="flex flex-col gap-2 sm:flex-row">
                <input
                  value={customPath}
                  onChange={(e) => setCustomPath(e.target.value)}
                  placeholder="C:\ffmpeg\bin\ffmpeg.exe"
                  className="input-base flex-1 font-mono text-[11.5px]"
                  spellCheck={false}
                />
                <Button size="md" variant="ghost" onClick={pickFfmpeg} icon={<FolderOpen size={14} />}>
                  浏览
                </Button>
                <Button size="md" variant="secondary" onClick={applyCustomPath} loading={applyingCustom}>
                  应用
                </Button>
              </div>
            </Field>
          </div>

          {ffmpegStatus.managedVersions.length > 0 && (
            <div className="mt-4">
              <div className="mb-2 text-[11.5px] font-medium text-paper/75">应用下载的版本</div>
              <div className="space-y-1.5">
                {ffmpegStatus.managedVersions.map((m) => (
                  <div
                    key={m.version}
                    className="flex flex-wrap items-center gap-3 rounded-xl border border-white/[0.06] bg-white/[0.025] px-3.5 py-2.5"
                  >
                    <div className="min-w-0 flex-1">
                      <div className="flex items-center gap-2">
                        <span className="font-mono text-[12px] text-paper/85">{m.version}</span>
                        {m.active && <Badge tone="ok">使用中</Badge>}
                      </div>
                      <div className="truncate font-mono text-[10px] text-muted/65">{m.ffmpegVersion}</div>
                    </div>
                    {!m.active && m.version !== ffmpegStatus.activeManaged && (
                      <Button size="sm" variant="secondary" onClick={() => useManaged(m.version)}>
                        使用此版本
                      </Button>
                    )}
                    {m.active && <span className="text-[10.5px] text-ok-400">当前引擎</span>}
                  </div>
                ))}
              </div>
            </div>
          )}
        </SettingsCard>

        <SettingsCard title="关于" icon={<Info size={16} />} description="版本、数据目录与插件协议。">
          <div className="space-y-2.5 text-[12px]">
            <AboutRow label="应用版本" value={`v${bootstrap.appVersion}`} />
            <AboutRow label="数据目录" value={bootstrap.dataDir} mono />
            <AboutRow label="插件 API" value="v1 · QuickJS sandbox" />
            <AboutRow label="商店 topic" value="live-recorder-plugin" mono />
            <AboutRow label="ffmpeg" value={ffmpegStatus.version ?? "未安装"} mono />
            <AboutRow label="本地媒体服务" value={bootstrap.mediaBase} mono />
            <p className="pt-2 text-[11px] leading-relaxed text-muted">
              Live Recorder 本身不包含任何站点解析逻辑，也不绕过 DRM 或付费限制。录制的可用性取决于第三方插件与直播源。
              ffmpeg 由 GyanD/codexffmpeg 提供，遵循其各自许可证。
            </p>
          </div>
        </SettingsCard>
      </div>
      ) : (
        <div className="space-y-5">
          <PluginsPanel bootstrap={bootstrap} onRefresh={onRefresh} notify={notify} />
          <MouflonKeysCard notify={notify} />
        </div>
      )}

      {dirty && tab === "general" && (
        <div className="fixed bottom-0 left-[232px] right-0 z-30 border-t border-white/[0.08] bg-ink-900/95 px-6 py-3 backdrop-blur-md">
          <div className="mx-auto flex max-w-[1100px] items-center justify-between gap-3">
            <span className="text-[12px] text-muted">有尚未保存的设置更改</span>
            <Button variant="primary" size="sm" onClick={save} loading={saving} icon={!saving ? <Save size={13} /> : undefined}>
              保存更改
            </Button>
          </div>
        </div>
      )}
    </div>
  );
}

function SettingsTabButton({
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
      aria-pressed={active}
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

function SettingsCard({
  title,
  icon,
  description,
  children,
}: {
  title: string;
  icon: React.ReactNode;
  description?: string;
  children: React.ReactNode;
}) {
  return (
    <section className="panel overflow-hidden">
      <div className="flex items-start gap-3 border-b border-white/[0.06] px-5 py-4">
        <div className="grid h-8 w-8 shrink-0 place-items-center rounded-lg border border-white/[0.07] bg-white/[0.035] text-paper/60">
          {icon}
        </div>
        <div>
          <h2 className="font-display text-[14px] font-semibold text-paper">{title}</h2>
          {description && <p className="mt-0.5 text-[11.5px] text-muted">{description}</p>}
        </div>
      </div>
      <div className="p-5">{children}</div>
    </section>
  );
}

function SettingRow({
  title,
  description,
  checked,
  onChange,
}: {
  title: string;
  description: string;
  checked: boolean;
  onChange: (next: boolean) => void;
}) {
  return (
    <div className="flex items-center justify-between gap-6 py-3.5 first:pt-0 last:pb-0">
      <div className="min-w-0">
        <div className="text-[12.5px] font-medium text-paper/90">{title}</div>
        <div className="mt-0.5 text-[11.5px] leading-relaxed text-muted">{description}</div>
      </div>
      <Toggle checked={checked} onChange={onChange} label={title} />
    </div>
  );
}

function AboutRow({ label, value, mono = false }: { label: string; value: string; mono?: boolean }) {
  return (
    <div className="flex items-start justify-between gap-4">
      <span className="w-[92px] shrink-0 text-muted">{label}</span>
      <span className={"min-w-0 flex-1 break-all text-right text-paper/70 " + (mono ? "font-mono text-[11px]" : "")}>
        {value}
      </span>
    </div>
  );
}
