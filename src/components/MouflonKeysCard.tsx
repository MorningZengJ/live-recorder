import { useCallback, useEffect, useState } from "react";
import {
  Eye,
  EyeOff,
  KeyRound,
  Plus,
  RefreshCw,
  Save,
  Trash2,
} from "lucide-react";
import type { MouflonKeyView, MouflonStatus } from "../lib/types";
import { api, normalizeError } from "../lib/ipc";
import { formatRelative } from "../lib/format";
import { Badge, Button, ErrorPanel, Field } from "./ui";

interface MouflonKeysCardProps {
  notify: (kind: "success" | "error" | "info", message: string) => void;
}

export function MouflonKeysCard({ notify }: MouflonKeysCardProps) {
  const [status, setStatus] = useState<MouflonStatus | null>(null);
  const [keys, setKeys] = useState<MouflonKeyView[]>([]);
  const [syncUrl, setSyncUrl] = useState("");
  const [token, setToken] = useState("");
  const [showToken, setShowToken] = useState(false);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [savingSync, setSavingSync] = useState(false);
  const [syncing, setSyncing] = useState(false);
  const [pkey, setPkey] = useState("");
  const [pdkey, setPdkey] = useState("");
  const [keystream, setKeystream] = useState("");
  const [adding, setAdding] = useState(false);
  const [removing, setRemoving] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    const [nextStatus, nextKeys] = await Promise.all([
      api.mouflonGetStatus(),
      api.mouflonListKeys(),
    ]);
    setStatus(nextStatus);
    setKeys(nextKeys);
    return nextStatus;
  }, []);

  useEffect(() => {
    let cancelled = false;
    (async () => {
      setLoading(true);
      try {
        const [nextStatus, nextKeys] = await Promise.all([
          api.mouflonGetStatus(),
          api.mouflonListKeys(),
        ]);
        if (cancelled) return;
        setStatus(nextStatus);
        setKeys(nextKeys);
        setSyncUrl(nextStatus.syncUrl);
        setLoadError(null);
      } catch (e) {
        if (!cancelled) setLoadError(normalizeError(e).message);
      } finally {
        if (!cancelled) setLoading(false);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, []);

  const saveSync = async (clearToken = false) => {
    setSavingSync(true);
    try {
      const next = await api.mouflonSaveSync(
        clearToken ? status?.syncUrl ?? syncUrl.trim() : syncUrl.trim(),
        clearToken ? null : token.trim() || null,
        clearToken,
      );
      setStatus(next);
      if (clearToken) {
        setToken("");
        notify("success", "已清除 Mouflon 同步 Token");
      } else {
        setToken("");
        notify("success", "Mouflon 同步配置已保存");
      }
    } catch (e) {
      notify("error", normalizeError(e).message);
    } finally {
      setSavingSync(false);
    }
  };

  const syncNow = async () => {
    setSyncing(true);
    try {
      const next = await api.mouflonSyncNow();
      setStatus(next);
      await refresh();
      notify("success", `Mouflon 密钥同步完成，共 ${next.keyCount} 个密钥`);
    } catch (e) {
      notify("error", normalizeError(e).message);
      try {
        await refresh();
      } catch {
        // Keep the sync error toast; status reload is best-effort.
      }
    } finally {
      setSyncing(false);
    }
  };

  const addKey = async () => {
    const keyId = pkey.trim();
    const secret = pdkey.trim() || null;
    const streamHex = keystream.trim() || null;
    if (!keyId) {
      notify("error", "请填写 pkey");
      return;
    }
    if (!secret && !streamHex) {
      notify("error", "pdkey 与 keystream 至少填写一项");
      return;
    }
    setAdding(true);
    try {
      const nextKeys = await api.mouflonAddKey(keyId, secret, streamHex);
      setKeys(nextKeys);
      setPkey("");
      setPdkey("");
      setKeystream("");
      await refresh();
      notify("success", "Mouflon 密钥已保存");
    } catch (e) {
      notify("error", normalizeError(e).message);
    } finally {
      setAdding(false);
    }
  };

  const removeKey = async (keyId: string) => {
    setRemoving(keyId);
    try {
      const nextKeys = await api.mouflonRemoveKey(keyId);
      setKeys(nextKeys);
      await refresh();
      notify("success", "已删除 Mouflon 密钥");
    } catch (e) {
      notify("error", normalizeError(e).message);
    } finally {
      setRemoving(null);
    }
  };

  return (
    <section className="panel overflow-hidden">
      <div className="flex items-start gap-3 border-b border-white/[0.06] px-5 py-4">
        <div className="grid h-8 w-8 shrink-0 place-items-center rounded-lg border border-white/[0.07] bg-white/[0.035] text-paper/60">
          <KeyRound size={16} />
        </div>
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-2">
            <h2 className="font-display text-[14px] font-semibold text-paper">
              Mouflon 分片解密密钥
            </h2>
            <Badge tone="outline">{status?.keyCount ?? 0} 个密钥</Badge>
            {status && !status.syncEnabled && <Badge tone="warn">自动同步已关闭</Badge>}
          </div>
          <p className="mt-0.5 text-[11.5px] leading-relaxed text-muted">
            用于解密 Stripchat HLS 分片文件名（不是 DRM）。默认从社区同步地址拉取，也可手动维护
            pkey → pdkey / keystream；密钥值不会回传到界面或写入日志。
          </p>
        </div>
      </div>

      <div className="space-y-5 p-5">
        {loadError && <ErrorPanel title="无法读取 Mouflon 配置" message={loadError} compact />}

        <div className="space-y-4">
          <Field
            label="同步地址"
            hint="默认 https://mouflon.chantrail.com；留空保存则关闭自动同步，仅使用手动密钥。请求沿用设置中的网络代理。"
          >
            <div className="flex flex-col gap-2 sm:flex-row">
              <input
                value={syncUrl}
                onChange={(e) => setSyncUrl(e.target.value)}
                placeholder="https://mouflon.chantrail.com"
                disabled={loading || savingSync}
                spellCheck={false}
                className="input-base flex-1 font-mono text-[12px]"
              />
              <Button
                variant="secondary"
                onClick={() => saveSync(false)}
                loading={savingSync}
                disabled={loading}
                icon={!savingSync ? <Save size={13} /> : undefined}
              >
                保存配置
              </Button>
              <Button
                variant="secondary"
                onClick={syncNow}
                loading={syncing}
                disabled={loading || savingSync || !status?.syncEnabled}
                icon={!syncing ? <RefreshCw size={13} /> : undefined}
              >
                立即同步
              </Button>
            </div>
          </Field>

          <Field
            label="同步 Token（可选）"
            hint="用于需要鉴权的自定义同步地址；保存在 Windows 凭据管理器，不写入配置文件。"
          >
            <div className="flex flex-col gap-2 sm:flex-row">
              <div className="relative flex-1">
                <input
                  type={showToken ? "text" : "password"}
                  value={token}
                  onChange={(e) => setToken(e.target.value)}
                  placeholder={
                    status?.hasSyncToken ? "已保存 Token，输入新值可替换" : "可选 Bearer Token"
                  }
                  disabled={loading || savingSync}
                  spellCheck={false}
                  autoComplete="off"
                  className="input-base pr-10 font-mono text-[12px]"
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
              {status?.hasSyncToken && (
                <Button
                  variant="ghost"
                  onClick={() => saveSync(true)}
                  disabled={savingSync}
                  icon={<Trash2 size={13} />}
                >
                  清除 Token
                </Button>
              )}
            </div>
          </Field>

          <div className="flex flex-wrap items-center gap-x-4 gap-y-1 text-[11px] text-muted">
            <span>
              {status?.autoSyncedAt
                ? `上次自动同步：${formatRelative(status.autoSyncedAt)}`
                : "尚未自动同步"}
            </span>
            {status?.manualUpdatedAt && (
              <span>手动修改：{formatRelative(status.manualUpdatedAt)}</span>
            )}
          </div>
          {status?.lastSyncError && (
            <div className="rounded-xl border border-rec-500/20 bg-rec-500/[0.055] px-3.5 py-2.5 text-[11.5px] leading-relaxed text-rec-400">
              最近一次同步失败：{status.lastSyncError}
            </div>
          )}
        </div>

        <div className="hairline" />

        <div>
          <div className="text-[12.5px] font-medium text-paper/90">手动添加 / 更新密钥</div>
          <p className="mt-0.5 text-[11px] leading-relaxed text-muted">
            填写 pkey 以及 pdkey 或 keystream（十六进制，至少 16 字节）。同一 pkey 两者都有时优先使用
            pdkey。
          </p>
          <div className="mt-3 grid gap-2 lg:grid-cols-[1fr_1fr_1.2fr_auto]">
            <input
              value={pkey}
              onChange={(e) => setPkey(e.target.value)}
              placeholder="pkey"
              disabled={adding}
              spellCheck={false}
              className="input-base h-9 font-mono text-[11.5px]"
            />
            <input
              value={pdkey}
              onChange={(e) => setPdkey(e.target.value)}
              placeholder="pdkey（可选）"
              disabled={adding}
              spellCheck={false}
              autoComplete="off"
              className="input-base h-9 font-mono text-[11.5px]"
            />
            <input
              value={keystream}
              onChange={(e) => setKeystream(e.target.value)}
              placeholder="keystream hex（可选）"
              disabled={adding}
              spellCheck={false}
              autoComplete="off"
              className="input-base h-9 font-mono text-[11.5px]"
            />
            <Button
              variant="secondary"
              onClick={addKey}
              loading={adding}
              disabled={!pkey.trim() || (!pdkey.trim() && !keystream.trim())}
              icon={!adding ? <Plus size={13} /> : undefined}
              className="h-9"
            >
              保存密钥
            </Button>
          </div>
        </div>

        <div>
          <div className="mb-2 flex items-center justify-between">
            <div className="text-[12.5px] font-medium text-paper/90">已保存的密钥</div>
            <span className="text-[10.5px] text-muted/65">按键名排序</span>
          </div>
          {loading ? (
            <div className="rounded-xl border border-white/[0.055] bg-black/15 p-4 text-[11.5px] text-muted">
              正在读取…
            </div>
          ) : keys.length === 0 ? (
            <div className="rounded-xl border border-white/[0.055] bg-black/15 p-4 text-[11.5px] text-muted">
              还没有可用密钥。可点击「立即同步」，或在上方手动添加。
            </div>
          ) : (
            <div className="space-y-1.5">
              {keys.map((key) => (
                <div
                  key={key.pkey}
                  className="flex flex-wrap items-center gap-2 rounded-xl border border-white/[0.055] bg-white/[0.025] px-3.5 py-2.5"
                >
                  <span
                    className="max-w-[220px] truncate font-mono text-[11.5px] text-paper/80"
                    title={key.pkey}
                  >
                    {key.pkey}
                  </span>
                  {key.hasPdkey && <Badge tone="ok">pdkey</Badge>}
                  {key.hasKeystream && <Badge tone="violet">keystream</Badge>}
                  <Badge tone={key.source === "manual" ? "info" : "outline"}>
                    {key.source === "manual" ? "手动" : "自动同步"}
                  </Badge>
                  <span className="ml-auto text-[10.5px] text-muted/65">
                    {key.updatedAt ? formatRelative(key.updatedAt) : ""}
                  </span>
                  <Button
                    size="sm"
                    variant="ghost"
                    loading={removing === key.pkey}
                    disabled={removing !== null}
                    onClick={() => removeKey(key.pkey)}
                    icon={removing !== key.pkey ? <Trash2 size={12} /> : undefined}
                    aria-label={`删除 ${key.pkey} 的密钥`}
                    className="text-muted hover:bg-rec-500/10 hover:text-rec-400"
                  />
                </div>
              ))}
            </div>
          )}
        </div>
      </div>
    </section>
  );
}
