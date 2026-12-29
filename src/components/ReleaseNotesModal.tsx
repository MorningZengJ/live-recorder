import { useCallback, useMemo } from "react";
import ReactMarkdown, { type Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import { useTranslation } from "react-i18next";
import { ExternalLink } from "lucide-react";
import type { StoreReleaseNote, StoreUpdate } from "../lib/types";
import { api, normalizeError } from "../lib/ipc";
import { formatRelative } from "../lib/format";
import { Button, Modal, Notice } from "./ui";
import { createMarkdownComponents } from "./Markdown";

interface ReleaseNotesModalProps {
  name: string;
  repo: string;
  update: StoreUpdate;
  onClose: () => void;
  notify: (kind: "success" | "error" | "info", message: string) => void;
}

export function ReleaseNotesModal({ name, repo, update, onClose, notify }: ReleaseNotesModalProps) {
  const { t } = useTranslation(["plugins", "common"]);

  const openLink = useCallback(
    async (href?: string | null) => {
      if (!href) return;
      let target: URL;
      try {
        target = new URL(href, "https://github.com");
      } catch {
        return;
      }
      if (target.protocol !== "http:" && target.protocol !== "https:") return;
      try {
        await api.openExternalUrl(target.toString());
      } catch (e) {
        notify("error", normalizeError(e).message);
      }
    },
    [notify],
  );

  const markdownComponents = useMemo(() => createMarkdownComponents(openLink), [openLink]);
  const releasesWithBody = useMemo(
    () => update.releases.filter((release) => (release.body ?? "").trim().length > 0),
    [update.releases],
  );

  const subtitle =
    update.currentTag && update.latestTag
      ? t("store.releaseNotes.fromTo", { from: update.currentTag, to: update.latestTag })
      : update.latestTag
        ? t("store.releaseNotes.latestOnly", { tag: update.latestTag })
        : undefined;

  const githubUrl = useMemo(() => {
    const releaseUrl = update.releases.find((release) => release.htmlUrl)?.htmlUrl;
    if (releaseUrl) return releaseUrl;
    if (update.latestTag) {
      return `https://github.com/${repo}/releases/tag/${encodeURIComponent(update.latestTag)}`;
    }
    return `https://github.com/${repo}/releases`;
  }, [repo, update.latestTag, update.releases]);

  return (
    <Modal
      open={true}
      onClose={onClose}
      title={t("store.releaseNotes.title", { name })}
      subtitle={subtitle}
      width="max-w-2xl"
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>
            {t("common:actions.close")}
          </Button>
          <Button variant="secondary" onClick={() => void openLink(githubUrl)} icon={<ExternalLink size={13} />}>
            {t("store.releaseNotes.openOnGithub")}
          </Button>
        </>
      }
    >
      <div className="space-y-4">
        {update.notesTruncated && (
          <Notice tone="neutral">
            {t("store.releaseNotes.truncated", { count: update.releases.length })}
          </Notice>
        )}
        {releasesWithBody.length === 0 ? (
          <Notice tone="neutral">{t("store.releaseNotes.empty")}</Notice>
        ) : (
          releasesWithBody.map((release) => (
            <ReleaseSection
              key={release.tag}
              release={release}
              components={markdownComponents}
              openLink={openLink}
            />
          ))
        )}
      </div>
    </Modal>
  );
}

function ReleaseSection({
  release,
  components,
  openLink,
}: {
  release: StoreReleaseNote;
  components: Components;
  openLink: (href?: string | null) => void;
}) {
  const { t } = useTranslation(["plugins", "common"]);
  const title = release.name?.trim();
  const published = release.publishedAt ? formatRelative(release.publishedAt) : "";
  return (
    <section className="rounded-xl border border-white/[0.06] bg-black/15 p-4">
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-white/[0.055] pb-2.5">
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <span className="rounded-md bg-white/[0.06] px-1.5 py-0.5 font-mono text-[11px] text-paper/70">
            {release.tag}
          </span>
          {title && title !== release.tag && (
            <span className="truncate font-display text-[13.5px] font-semibold text-paper">{title}</span>
          )}
        </div>
        <div className="flex items-center gap-3 text-[11px] text-muted">
          {published && <span>{t("store.releaseNotes.publishedAt", { time: published })}</span>}
          {release.htmlUrl && (
            <button
              type="button"
              onClick={() => openLink(release.htmlUrl)}
              className="inline-flex items-center gap-1 transition-colors hover:text-paper"
            >
              <ExternalLink size={11} />
              {t("store.releaseNotes.viewRelease")}
            </button>
          )}
        </div>
      </div>
      <div className="selectable mt-1.5">
        <ReactMarkdown remarkPlugins={[remarkGfm]} components={components}>
          {release.body ?? ""}
        </ReactMarkdown>
      </div>
    </section>
  );
}
