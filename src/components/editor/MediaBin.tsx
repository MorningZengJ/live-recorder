import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { AudioLines, Film, Loader2, Plus, Search, Video, X } from "lucide-react";
import type { MediaInfo, Recording } from "../../lib/types";
import { isAudioOnlyRecording } from "../../lib/editor";
import { filterRecordings } from "../../lib/library";
import { cx, formatDuration } from "../../lib/format";

export function MediaBin({
  library,
  mediaBase,
  infoById,
  addingId,
  failedThumbs,
  onThumbError,
  onAdd,
}: {
  library: Recording[];
  mediaBase: string;
  infoById: Record<string, MediaInfo>;
  addingId: string | null;
  failedThumbs: Set<string>;
  onThumbError: (id: string) => void;
  onAdd: (recording: Recording) => void;
}) {
  const { t } = useTranslation(["editor", "common"]);
  const [query, setQuery] = useState("");
  const filtered = useMemo(() => filterRecordings(library, query), [library, query]);

  return (
    <aside className="panel flex h-full min-h-0 flex-col overflow-hidden">
      <div className="border-b border-white/[0.06] p-3">
        <div className="flex items-center justify-between gap-2">
          <div className="text-[12px] font-semibold text-paper">{t("mediaBin.title")}</div>
          <span className="font-mono text-[10px] text-muted">
            {t("common:counts.items", { count: library.length })}
          </span>
        </div>
        <div className="relative mt-2">
          <Search size={12} className="pointer-events-none absolute left-2.5 top-1/2 -translate-y-1/2 text-muted" />
          <input
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            placeholder={t("mediaBin.searchPlaceholder")}
            spellCheck={false}
            className="input-base h-8 py-0 pl-7 pr-7 text-[11.5px]"
          />
          {query !== "" && (
            <button
              type="button"
              onClick={() => setQuery("")}
              aria-label={t("mediaBin.clearSearch")}
              className="absolute right-2 top-1/2 -translate-y-1/2 text-muted transition-colors hover:text-paper"
            >
              <X size={11} />
            </button>
          )}
        </div>
      </div>

      <div className="thin-scroll min-h-0 flex-1 overflow-y-auto p-2">
        {filtered.length === 0 ? (
          <div className="px-3 py-10 text-center text-[11.5px] leading-relaxed text-muted">
            {library.length === 0 ? t("mediaBin.emptyLibrary") : t("mediaBin.noMatches")}
          </div>
        ) : (
          <div className="space-y-1">
            {filtered.map((rec) => {
              const info = infoById[rec.id];
              const audioOnly = info ? !info.hasVideo && info.hasAudio : isAudioOnlyRecording(rec);
              const showThumb = Boolean(rec.thumbnailUrl) && !audioOnly && !failedThumbs.has(rec.id);
              const busy = addingId === rec.id;
              return (
                <div
                  key={rec.id}
                  className="group flex items-center gap-2 rounded-lg border border-transparent p-1.5 transition-colors hover:border-white/[0.07] hover:bg-white/[0.04]"
                >
                  <div className="relative aspect-video w-[62px] shrink-0 overflow-hidden rounded-md bg-ink-800">
                    <div className="grid h-full w-full place-items-center text-paper/25">
                      {audioOnly ? <AudioLines size={14} /> : <Film size={14} />}
                    </div>
                    {showThumb && (
                      <img
                        src={rec.thumbnailUrl ?? undefined}
                        alt=""
                        loading="lazy"
                        className="absolute inset-0 h-full w-full object-cover"
                        onError={() => onThumbError(rec.id)}
                      />
                    )}
                    <span className="pointer-events-none absolute bottom-0.5 right-0.5 rounded bg-black/65 px-1 font-mono text-[8px] text-white/85">
                      {formatDuration(rec.durationMs)}
                    </span>
                  </div>
                  <div className="min-w-0 flex-1">
                    <div className="truncate text-[11.5px] font-medium text-paper/85" title={rec.title}>
                      {rec.title}
                    </div>
                    <div className="mt-0.5 flex items-center gap-1 truncate text-[10px] text-muted/80">
                      {audioOnly ? (
                        <span className="inline-flex items-center gap-1">
                          <AudioLines size={9} /> {t("mediaBin.audio")}
                        </span>
                      ) : (
                        <span className="inline-flex items-center gap-1">
                          <Video size={9} /> {t("mediaBin.video")}
                        </span>
                      )}
                      {info && !info.hasAudio && !audioOnly && (
                        <span className="text-muted/60">{t("mediaBin.noAudioTrack")}</span>
                      )}
                    </div>
                  </div>
                  <button
                    type="button"
                    onClick={() => onAdd(rec)}
                    disabled={busy}
                    aria-label={t("mediaBin.addLabel", { title: rec.title })}
                    title={t("mediaBin.addToTimeline")}
                    className={cx(
                      "grid h-6 w-6 shrink-0 place-items-center rounded-md border border-white/[0.09] bg-white/[0.04] text-paper/70 transition-colors hover:border-rec-500/40 hover:bg-rec-500/15 hover:text-rec-400",
                      busy && "opacity-60",
                    )}
                  >
                    {busy ? <Loader2 size={12} className="animate-spin" /> : <Plus size={13} />}
                  </button>
                </div>
              );
            })}
          </div>
        )}
      </div>

      <div className="border-t border-white/[0.06] px-3 py-2 text-[10.5px] leading-relaxed text-muted/80">
        {t("mediaBin.footerHint")}
      </div>
    </aside>
  );
}
