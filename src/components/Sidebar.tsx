import {
  Circle,
  Cpu,
  Film,
  Heart,
  Library,
  Radio,
  Settings,
  type LucideIcon,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import type { Bootstrap, PageKey } from "../lib/types";
import { cx } from "../lib/format";

type NavLabelKey = "nav.record" | "nav.follows" | "nav.library" | "nav.settings";
type NavHintKey = "nav.recordHint" | "nav.followsHint" | "nav.libraryHint" | "nav.settingsHint";

const NAV: Array<{ key: PageKey; labelKey: NavLabelKey; icon: LucideIcon; hintKey: NavHintKey }> = [
  { key: "record", labelKey: "nav.record", icon: Radio, hintKey: "nav.recordHint" },
  { key: "follows", labelKey: "nav.follows", icon: Heart, hintKey: "nav.followsHint" },
  { key: "library", labelKey: "nav.library", icon: Library, hintKey: "nav.libraryHint" },
  { key: "settings", labelKey: "nav.settings", icon: Settings, hintKey: "nav.settingsHint" },
];

export function Sidebar({
  bootstrap,
  page,
  onNavigate,
}: {
  bootstrap: Bootstrap;
  page: PageKey;
  onNavigate: (page: PageKey) => void;
}) {
  const { t } = useTranslation(["app", "common"]);
  const activeCount = bootstrap.sessions.filter((s) =>
    ["starting", "recording", "reconnecting", "waiting", "finalizing"].includes(s.status),
  ).length;
  const recordingCount = bootstrap.sessions.filter(
    (s) => s.status === "recording" || s.status === "reconnecting" || s.status === "waiting",
  ).length;
  const ffmpegOk = bootstrap.ffmpeg.available;

  return (
    <aside className="relative z-20 flex h-full w-[232px] shrink-0 flex-col border-r border-white/[0.065] bg-ink-900/70">
      <div className="flex items-center gap-3 px-5 pb-5 pt-5">
        <div className="relative grid h-9 w-9 place-items-center rounded-xl border border-rec-500/25 bg-rec-500/[0.08]">
          <span className="absolute h-[22px] w-[22px] rounded-full border border-rec-500/40" />
          <span className="h-2.5 w-2.5 rounded-full bg-rec-500 shadow-[0_0_12px_rgba(255,75,62,0.55)]" />
        </div>
        <div className="min-w-0">
          <div className="font-display text-[13px] font-bold uppercase leading-none tracking-[0.14em] text-paper">
            Live Recorder
          </div>
          <div className="mt-1 font-mono text-[8.5px] uppercase tracking-[0.2em] text-muted/70">
            capture console
          </div>
        </div>
      </div>

      <nav className="space-y-1 px-2.5">
        {NAV.map((item) => {
          const Icon = item.icon;
          const active = page === item.key || (page === "watch" && item.key === "record");
          return (
            <button
              key={item.key}
              type="button"
              onClick={() => onNavigate(item.key)}
              aria-current={active ? "page" : undefined}
              title={t(item.hintKey)}
              className={cx(
                "group relative flex w-full items-center gap-3 rounded-xl px-3 py-2.5 text-left transition-colors",
                active
                  ? "bg-white/[0.075] text-paper"
                  : "text-paper/55 hover:bg-white/[0.04] hover:text-paper/85",
              )}
            >
              {active && (
                <span className="absolute left-0 top-1/2 h-4 w-[2px] -translate-y-1/2 rounded-full bg-rec-500" />
              )}
              <Icon size={16} className={active ? "text-rec-400" : "text-paper/40 group-hover:text-paper/65"} />
              <span className="flex-1 text-[13px] font-medium">{t(item.labelKey)}</span>
              {item.key === "record" && recordingCount > 0 && (
                <span className="inline-flex h-4 min-w-4 items-center justify-center rounded-full bg-rec-500 px-1 font-mono text-[9.5px] font-semibold text-white">
                  {recordingCount}
                </span>
              )}
              {item.key === "follows" && bootstrap.follows.length > 0 && (
                <span className="font-mono text-[10px] text-muted/60">{bootstrap.follows.length}</span>
              )}
              {item.key === "library" && bootstrap.library.length > 0 && (
                <span className="font-mono text-[10px] text-muted/60">{bootstrap.library.length}</span>
              )}
            </button>
          );
        })}
      </nav>

      <div className="mx-3 mt-5 rounded-xl border border-white/[0.06] bg-black/20 p-3">
        <div className="flex items-center justify-between">
          <span className="inline-flex items-center gap-1.5 text-[10.5px] font-medium uppercase tracking-wider text-muted">
            <Circle size={7} fill={activeCount > 0 ? "#ff4b3e" : "#4a5262"} className={activeCount > 0 ? "text-rec-500" : "text-ink-600"} />
            {activeCount > 0 ? t("nav.recording") : t("nav.idle")}
          </span>
          <span className="font-mono text-[10px] text-muted/60">
            {activeCount > 0 ? t("common:counts.tasks", { count: activeCount }) : t("nav.standby")}
          </span>
        </div>
        <div className="mt-2 text-[11px] leading-relaxed text-paper/55">
          {activeCount > 0 ? t("nav.activeNote") : t("nav.idleNote")}
        </div>
        {activeCount > 0 && (
          <button
            type="button"
            onClick={() => onNavigate("record")}
            className="mt-2.5 inline-flex w-full items-center justify-center gap-1.5 rounded-lg bg-rec-500/[0.12] py-1.5 text-[11px] font-medium text-rec-400 transition-colors hover:bg-rec-500/[0.18]"
          >
            <Film size={11} />
            {t("nav.viewTasks")}
          </button>
        )}
      </div>

      <div className="mt-auto px-3 pb-4">
        <button
          type="button"
          onClick={() => onNavigate("settings")}
          className="flex w-full items-center gap-2.5 rounded-xl border border-white/[0.055] bg-white/[0.02] px-3 py-2.5 text-left transition-colors hover:border-white/[0.1] hover:bg-white/[0.04]"
        >
          <Cpu size={14} className={ffmpegOk ? "text-ok-400/80" : "text-warn-400"} />
          <div className="min-w-0 flex-1">
            <div className="flex items-center gap-1.5 text-[10.5px] font-medium text-paper/65">
              {t("nav.engine")}
              <span className={ffmpegOk ? "text-ok-400" : "text-warn-400"}>
                {ffmpegOk ? t("nav.ready") : t("nav.notDetected")}
              </span>
            </div>
            <div className="truncate font-mono text-[9.5px] text-muted/65">
              {bootstrap.ffmpeg.version ? bootstrap.ffmpeg.version : bootstrap.ffmpeg.message ?? t("nav.needsFfmpeg")}
            </div>
          </div>
          <span className={cx("h-1.5 w-1.5 shrink-0 rounded-full", ffmpegOk ? "bg-ok-400" : "bg-warn-400")} />
        </button>
        <div className="mt-2.5 flex items-center justify-between px-1 font-mono text-[9px] uppercase tracking-[0.14em] text-muted/50">
          <span>v{bootstrap.appVersion}</span>
          <span>Windows · x64</span>
        </div>
      </div>
    </aside>
  );
}
