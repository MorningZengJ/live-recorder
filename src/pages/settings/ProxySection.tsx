import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Globe, PlugZap, Split, Trash2 } from "lucide-react";
import type {
  ProxyMode,
  ProxyProfile,
  ProxyScope,
  ProxyTestResult,
  Settings,
} from "../../lib/types";
import { api, normalizeError } from "../../lib/ipc";
import { Button, Field } from "../../components/ui";
import { SettingsCard } from "./shared";

const DEFAULT_MODES: ProxyMode[] = ["system", "direct", "custom"];
const SCOPE_MODES: ProxyMode[] = ["inherit", "system", "direct", "custom"];
const OVERRIDE_SCOPES: Array<Exclude<ProxyScope, "default">> = [
  "recording",
  "store",
  "updates",
];

interface ProxySectionProps {
  draft: Settings;
  set: <K extends keyof Settings>(key: K, value: Settings[K]) => void;
}

interface ProxyProfileFieldsProps {
  scope: ProxyScope;
  profile: ProxyProfile;
  onChange: (patch: Partial<ProxyProfile>) => void;
}

/** Fields below the mode selector: custom proxy inputs plus the connection test. */
function ProxyProfileFields({ scope, profile, onChange }: ProxyProfileFieldsProps) {
  const { t } = useTranslation(["settings", "common"]);
  const [testing, setTesting] = useState(false);
  const [target, setTarget] = useState("");
  const [result, setResult] = useState<ProxyTestResult | null>(null);
  const [testError, setTestError] = useState<string | null>(null);

  // Clear stale test output whenever the profile or the probed target changes.
  useEffect(() => {
    setResult(null);
    setTestError(null);
  }, [profile, target]);

  const runTest = async () => {
    setTesting(true);
    setResult(null);
    setTestError(null);
    try {
      const response = await api.testProxy(scope, profile, target);
      setResult(response);
    } catch (error) {
      setTestError(normalizeError(error).message);
    } finally {
      setTesting(false);
    }
  };

  const scopeLabel = t(`proxy.scopeLabels.${scope}`);
  const passwordCleared = profile.password === "";

  return (
    <div className="space-y-3">
      {profile.mode === "custom" && (
        <div className="space-y-3 rounded-xl border border-white/[0.06] bg-white/[0.02] p-3.5">
          <Field label={t("proxy.fields.url.label")} hint={t("proxy.fields.url.hint")}>
            <input
              aria-label={t("proxy.fields.urlFor", { scope: scopeLabel })}
              value={profile.url}
              onChange={(event) => onChange({ url: event.target.value })}
              placeholder={t("proxy.fields.url.placeholder")}
              className="input-base flex-1 font-mono text-[12px]"
              spellCheck={false}
              autoComplete="off"
            />
          </Field>
          <div className="grid gap-3 sm:grid-cols-2">
            <Field label={t("proxy.fields.username.label")}>
              <input
                aria-label={t("proxy.fields.usernameFor", { scope: scopeLabel })}
                value={profile.username}
                onChange={(event) => onChange({ username: event.target.value })}
                className="input-base flex-1 font-mono text-[12px]"
                spellCheck={false}
                autoComplete="off"
              />
            </Field>
            <Field label={t("proxy.fields.password.label")}>
              <input
                aria-label={t("proxy.fields.passwordFor", { scope: scopeLabel })}
                type="password"
                value={profile.password ?? ""}
                onChange={(event) => onChange({ password: event.target.value })}
                placeholder={
                  profile.hasPassword
                    ? t("proxy.fields.password.savedPlaceholder")
                    : t("proxy.fields.password.placeholder")
                }
                className="input-base flex-1 font-mono text-[12px]"
                spellCheck={false}
                autoComplete="new-password"
              />
            </Field>
          </div>
          {profile.hasPassword && (
            <div className="flex items-center gap-3 text-[11.5px] text-muted">
              {passwordCleared ? (
                <span>{t("proxy.fields.password.willClear")}</span>
              ) : (
                <Button
                  variant="ghost"
                  size="sm"
                  icon={<Trash2 size={13} />}
                  onClick={() => onChange({ password: "" })}
                >
                  {t("proxy.fields.password.clear")}
                </Button>
              )}
            </div>
          )}
          <Field label={t("proxy.fields.noProxy.label")} hint={t("proxy.fields.noProxy.hint")}>
            <input
              aria-label={t("proxy.fields.noProxyFor", { scope: scopeLabel })}
              value={profile.noProxy}
              onChange={(event) => onChange({ noProxy: event.target.value })}
              className="input-base flex-1 font-mono text-[12px]"
              spellCheck={false}
              autoComplete="off"
            />
          </Field>
        </div>
      )}

      {profile.mode === "system" && (
        <p className="text-[11.5px] leading-relaxed text-muted">
          {t("proxy.modeHints.system")}
        </p>
      )}
      {profile.mode === "direct" && (
        <p className="text-[11.5px] leading-relaxed text-muted">
          {t("proxy.modeHints.direct")}
        </p>
      )}

      <div className="space-y-2">
        <div className="flex flex-wrap items-center gap-2.5">
          <input
            aria-label={t("proxy.test.targetLabel", { scope: scopeLabel })}
            value={target}
            onChange={(event) => setTarget(event.target.value)}
            placeholder={t("proxy.test.targetPlaceholder")}
            className="input-base h-8 min-w-[200px] flex-1 font-mono text-[11.5px]"
            spellCheck={false}
            autoComplete="off"
          />
          <Button
            variant="secondary"
            size="sm"
            aria-label={t("proxy.test.buttonFor", { scope: scopeLabel })}
            loading={testing}
            disabled={testing}
            icon={!testing ? <PlugZap size={13} /> : undefined}
            onClick={() => void runTest()}
          >
            {testing ? t("proxy.test.testing") : t("proxy.test.button")}
          </Button>
          <div aria-live="polite" className="min-w-0 text-[11.5px]">
            {result && (
              <span className={result.ok ? "text-ok-400" : "text-rec-400"}>
                {result.ok
                  ? t("proxy.test.success", {
                      latency: result.latencyMs,
                      status: result.status ?? "—",
                    })
                  : (result.message ?? t("proxy.test.failure"))}
              </span>
            )}
            {testError && <span className="text-rec-400">{testError}</span>}
          </div>
        </div>
        <p className="text-[10.5px] leading-relaxed text-muted/80">
          {t("proxy.test.targetHint")}
        </p>
        {result && (
          <div className="text-[10.5px] text-muted/70">
            {t("proxy.test.target", { target: result.target })}
          </div>
        )}
      </div>
    </div>
  );
}

function ProxyProfileEditor({
  scope,
  profile,
  onChange,
  allowInherit = false,
}: {
  scope: ProxyScope;
  profile: ProxyProfile;
  onChange: (patch: Partial<ProxyProfile>) => void;
  allowInherit?: boolean;
}) {
  const { t } = useTranslation(["settings", "common"]);
  const modes = allowInherit ? SCOPE_MODES : DEFAULT_MODES;
  const scopeLabel = t(`proxy.scopeLabels.${scope}`);

  return (
    <div className="space-y-3">
      <Field label={t("proxy.fields.mode")}>
        <select
          aria-label={t("proxy.fields.modeFor", { scope: scopeLabel })}
          value={profile.mode}
          onChange={(event) => onChange({ mode: event.target.value as ProxyMode })}
          className="input-base h-10 max-w-xs"
        >
          {modes.map((mode) => (
            <option key={mode} value={mode}>
              {t(`proxy.modes.${mode}`)}
            </option>
          ))}
        </select>
      </Field>
      <ProxyProfileFields scope={scope} profile={profile} onChange={onChange} />
    </div>
  );
}

export function ProxySection({ draft, set }: ProxySectionProps) {
  const { t } = useTranslation(["settings", "common"]);

  const updateProfile = (scope: ProxyScope, patch: Partial<ProxyProfile>) => {
    set("proxy", {
      ...draft.proxy,
      [scope]: { ...draft.proxy[scope], ...patch },
    });
  };

  const defaultMode = t(`proxy.modes.${draft.proxy.default.mode}`);

  return (
    <>
      <SettingsCard
        title={t("proxy.default.title")}
        icon={<Globe size={16} />}
        description={t("proxy.default.description")}
      >
        <ProxyProfileEditor
          scope="default"
          profile={draft.proxy.default}
          onChange={(patch) => updateProfile("default", patch)}
        />
      </SettingsCard>

      <SettingsCard
        title={t("proxy.overrides.title")}
        icon={<Split size={16} />}
        description={t("proxy.overrides.description")}
      >
        <div className="divide-y divide-white/[0.055]">
          {OVERRIDE_SCOPES.map((scope) => {
            const profile = draft.proxy[scope];
            const scopeLabel = t(`proxy.scopeLabels.${scope}`);
            return (
              <div key={scope} className="py-4 first:pt-0 last:pb-0">
                <div className="flex items-start justify-between gap-4">
                  <div className="min-w-0">
                    <div className="text-[12.5px] font-medium text-paper/90">
                      {t(`proxy.scopes.${scope}.title`)}
                    </div>
                    <div className="mt-0.5 text-[11.5px] leading-relaxed text-muted">
                      {t(`proxy.scopes.${scope}.description`)}
                      {profile.mode === "inherit" && (
                        <span className="ml-1.5 text-paper/45">
                          {t("proxy.scopes.inheritHint", { mode: defaultMode })}
                        </span>
                      )}
                    </div>
                  </div>
                  <select
                    aria-label={t("proxy.fields.modeFor", { scope: scopeLabel })}
                    value={profile.mode}
                    onChange={(event) =>
                      updateProfile(scope, { mode: event.target.value as ProxyMode })
                    }
                    className="input-base h-9 w-[160px] shrink-0 text-[12px]"
                  >
                    {SCOPE_MODES.map((mode) => (
                      <option key={mode} value={mode}>
                        {t(`proxy.modes.${mode}`)}
                      </option>
                    ))}
                  </select>
                </div>
                {profile.mode !== "inherit" && (
                  <div className="mt-3">
                    <ProxyProfileFields
                      scope={scope}
                      profile={profile}
                      onChange={(patch) => updateProfile(scope, patch)}
                    />
                  </div>
                )}
              </div>
            );
          })}
        </div>
      </SettingsCard>
    </>
  );
}
