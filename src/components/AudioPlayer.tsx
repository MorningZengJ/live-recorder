import { AudioLines } from "lucide-react";
import { useTranslation } from "react-i18next";

export function AudioPlayer({
  sourceUrl,
  poster,
  title,
  autoPlay = false,
}: {
  sourceUrl: string;
  poster?: string | null;
  title?: string;
  autoPlay?: boolean;
}) {
  const { t } = useTranslation("watch");
  return (
    <div className="relative flex aspect-video w-full flex-col items-center justify-center overflow-hidden rounded-2xl border border-white/[0.07] bg-ink-900">
      {poster && (
        <img
          src={poster}
          alt=""
          className="pointer-events-none absolute inset-0 h-full w-full scale-110 object-cover opacity-20 blur-2xl"
        />
      )}
      <div className="pointer-events-none absolute inset-0 bg-gradient-to-b from-black/10 via-transparent to-black/40" />
      <div className="relative z-10 flex w-full max-w-lg flex-col items-center gap-4 px-6 text-center">
        <div className="grid h-16 w-16 place-items-center rounded-2xl border border-ok-500/25 bg-ok-500/[0.1] text-ok-400">
          <AudioLines size={28} />
        </div>
        <div className="min-w-0">
          <div className="text-[11px] font-medium uppercase tracking-[0.16em] text-muted">Audio recording</div>
          <div className="mt-1 truncate font-display text-[16px] font-semibold text-paper" title={title}>
            {title ?? t("audio.defaultTitle")}
          </div>
        </div>
        <audio
          controls
          autoPlay={autoPlay}
          preload="metadata"
          src={sourceUrl}
          className="w-full max-w-md"
        />
      </div>
    </div>
  );
}
