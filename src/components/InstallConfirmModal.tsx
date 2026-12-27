import { useEffect, useState } from "react";
import { Check, Download, ExternalLink, Globe, Package, ShieldAlert } from "lucide-react";
import type { StagedPluginInfo } from "../lib/types";
import { api, normalizeError } from "../lib/ipc";
import { pluginSourceLabel } from "../lib/format";
import { Button, ErrorPanel, Modal, Notice } from "./ui";

interface InstallConfirmModalProps {
  staged: StagedPluginInfo | null;
  onClose: (installed: boolean) => void;
  onError: (message: string) => void;
}

export function InstallConfirmModal({ staged, onClose, onError }: InstallConfirmModalProps) {
  const [approved, setApproved] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<{ message: string; details?: string | null; code?: string } | null>(null);

  useEffect(() => {
    setApproved(false);
    setBusy(false);
    setError(null);
  }, [staged?.stagingId]);

  if (!staged) return null;
  const m = staged.manifest;
  const newSet = new Set(staged.newPermissions);
  const isUpdate = Boolean(staged.replacesVersion);
  const canConfirm = !staged.needsApproval || approved;

  const handleClose = () => {
    if (busy) return;
    api.discardStaged(staged.stagingId).catch(() => undefined);
    onClose(false);
  };

  const confirm = async () => {
    if (!canConfirm) return;
    setBusy(true);
    setError(null);
    try {
      await api.activateStaged(staged.stagingId, staged.networkPermissions);
      onClose(true);
    } catch (e) {
      const err = normalizeError(e);
      setError({ message: err.message, details: err.details, code: err.code });
      onError(err.message);
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal
      open={true}
      onClose={handleClose}
      title={isUpdate ? "确认更新插件" : "确认安装插件"}
      subtitle="第三方插件由社区作者提供，请确认来源与权限后再启用。"
      width="max-w-xl"
      footer={
        <>
          <Button variant="ghost" onClick={handleClose} disabled={busy}>
            取消
          </Button>
          <Button
            variant="primary"
            onClick={confirm}
            loading={busy}
            disabled={!canConfirm}
            icon={isUpdate ? <Download size={15} /> : <Package size={15} />}
          >
            {isUpdate ? `更新到 v${m.version}` : "安装并启用"}
          </Button>
        </>
      }
    >
      <div className="space-y-5">
        <div className="flex items-start gap-4">
          <div className="grid h-14 w-14 shrink-0 place-items-center overflow-hidden rounded-2xl border border-white/[0.08] bg-white/[0.04]">
            {staged.iconDataUrl ? (
              <img src={staged.iconDataUrl} alt="" className="h-full w-full object-cover" />
            ) : (
              <Package size={24} className="text-paper/45" />
            )}
          </div>
          <div className="min-w-0 flex-1">
            <div className="flex flex-wrap items-center gap-2">
              <h3 className="font-display text-[17px] font-semibold text-paper">{m.name}</h3>
              <span className="rounded-md bg-white/[0.06] px-1.5 py-0.5 font-mono text-[10.5px] text-paper/60">
                v{m.version}
              </span>
            </div>
            <div className="mt-0.5 font-mono text-[11px] text-muted">{m.id}</div>
            <div className="mt-2 flex flex-wrap items-center gap-x-3 gap-y-1 text-[11.5px] text-muted">
              <span>{pluginSourceLabel(staged.source.kind)}</span>
              {staged.source.repo && (
                <span className="inline-flex items-center gap-1">
                  <ExternalLink size={11} />
                  {staged.source.repo}
                  {staged.source.releaseTag ? ` · ${staged.source.releaseTag}` : ""}
                </span>
              )}
              {staged.source.originalPath && <span className="max-w-[280px] truncate">{staged.source.originalPath}</span>}
              {m.author && <span>作者：{m.author}</span>}
            </div>
            {m.description && <p className="mt-2 text-[12.5px] leading-relaxed text-paper/70">{m.description}</p>}
            {isUpdate && (
              <div className="mt-2 text-[11.5px] text-info-400">
                将替换已安装版本 v{staged.replacesVersion}
              </div>
            )}
          </div>
        </div>

        <div>
          <div className="mb-2 flex items-center gap-2 text-[12.5px] font-medium text-paper/85">
            <Globe size={14} className="text-muted" />
            网络权限
          </div>
          {staged.networkPermissions.length === 0 ? (
            <div className="rounded-xl border border-white/[0.07] bg-white/[0.025] px-3.5 py-3 text-[12.5px] text-muted">
              此插件未请求任何网络访问权限。
            </div>
          ) : (
            <div className="flex flex-wrap gap-1.5">
              {staged.networkPermissions.map((domain) => (
                <span
                  key={domain}
                  className={
                    newSet.has(domain)
                      ? "rounded-lg border border-warn-400/30 bg-warn-400/[0.08] px-2.5 py-1 font-mono text-[11.5px] text-warn-400"
                      : "rounded-lg border border-white/[0.08] bg-white/[0.035] px-2.5 py-1 font-mono text-[11.5px] text-paper/65"
                  }
                >
                  {domain}
                  {newSet.has(domain) && <span className="ml-1.5 font-sans text-[10px] opacity-80">新增</span>}
                </span>
              ))}
            </div>
          )}
          <p className="mt-2 text-[11.5px] leading-relaxed text-muted">
            插件只能在已授权的域名上发起网络请求，无法读取本地文件、运行程序或访问应用数据。
          </p>
        </div>

        <div>
          <div className="mb-2 text-[12.5px] font-medium text-paper/85">匹配的网址</div>
          <div className="space-y-1.5">
            {m.match.slice(0, 4).map((p) => (
              <div key={p} className="truncate rounded-lg bg-black/25 px-3 py-1.5 font-mono text-[11.5px] text-paper/65">
                {p}
              </div>
            ))}
            {m.match.length > 4 && <div className="text-[11.5px] text-muted">以及另外 {m.match.length - 4} 条规则</div>}
          </div>
        </div>

        {staged.needsApproval ? (
          <div className="space-y-3">
            <Notice tone="warn">
              <div className="flex items-start gap-2">
                <ShieldAlert size={15} className="mt-0.5 shrink-0" />
                <span>
                  {isUpdate
                    ? "新版本请求了额外的网络权限。确认后才会热更新，运行中的录制不会中断。"
                    : "安装前请确认上方域名的访问权限。插件代码在受限的 QuickJS 沙箱中运行。"}
                </span>
              </div>
            </Notice>
            <label className="flex cursor-pointer items-start gap-2.5 rounded-xl border border-white/[0.07] bg-white/[0.025] px-3.5 py-3">
              <span
                className={
                  "mt-0.5 grid h-[18px] w-[18px] shrink-0 place-items-center rounded-[5px] border transition-colors " +
                  (approved ? "border-rec-500 bg-rec-500 text-white" : "border-white/20 bg-black/20")
                }
              >
                {approved && <Check size={12} strokeWidth={3} />}
              </span>
              <input
                type="checkbox"
                checked={approved}
                onChange={(e) => setApproved(e.target.checked)}
                className="sr-only"
              />
              <span className="text-[12.5px] leading-relaxed text-paper/80">
                我了解该插件来自第三方，并同意授予上述网络访问权限
              </span>
            </label>
          </div>
        ) : (
          <Notice tone="neutral">安装后立即生效，无需重启应用。你可以在 设置 → 插件 随时禁用或卸载。</Notice>
        )}

        {error && <ErrorPanel message={error.message} details={error.details} code={error.code} compact />}
      </div>
    </Modal>
  );
}
