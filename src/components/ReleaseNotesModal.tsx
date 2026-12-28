import { useCallback, useMemo } from "react";
import ReactMarkdown, { type Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import { useTranslation } from "react-i18next";
import { ExternalLink } from "lucide-react";
import type { StoreReleaseNote, StoreUpdate } from "../lib/types";
import { api, normalizeError } from "../lib/ipc";
import { formatRelative } from "../lib/format";
import { Button, Modal, Notice } from "./ui";

interface ReleaseNotesModalProps {
  name: string;
  repo: string;
  update: StoreUpdate;
  onClose: () => void;
  notify: (kind: "success" | "error" | "info", message: string) => void;
}

function createMarkdownComponents(openLink: (href?: string | null) => void): Components {
  return {
    h1: ({ children }) => (
      <h1 className="mt-5 font-display text-[17px] font-semibold text-paper first:mt-0">{children}</h1>
    ),
    h2: ({ children }) => (
      <h2 className="mt-5 font-display text-[15px] font-semibold text-paper first:mt-0">{children}</h2>
    ),
    h3: ({ children }) => (
      <h3 className="mt-4 font-display text-[13.5px] font-semibold text-paper/95">{children}</h3>
    ),
    h4: ({ children }) => (
      <h4 className="mt-3 text-[12.5px] font-semibold text-paper/90">{children}</h4>
    ),
    p: ({ children }) => (
      <p className="mt-2 text-[12.5px] leading-relaxed text-paper/75 first:mt-0">{children}</p>
    ),
    a: ({ href, children }) => (
      <a
        href={href}
        onClick={(event) => {
          event.preventDefault();
          openLink(href);
        }}
        className="break-words text-info-400 underline decoration-info-400/40 underline-offset-2 transition-colors hover:text-info-400/80"
      >
        {children}
      </a>
    ),
    ul: ({ children }) => (
      <ul className="mt-2 list-disc space-y-1 pl-5 text-[12.5px] leading-relaxed text-paper/75 marker:text-muted">
        {children}
      </ul>
    ),
    ol: ({ children }) => (
      <ol className="mt-2 list-decimal space-y-1 pl-5 text-[12.5px] leading-relaxed text-paper/75 marker:text-muted">
        {children}
      </ol>
    ),
    li: ({ children }) => <li className="pl-0.5">{children}</li>,
    strong: ({ children }) => <strong className="font-semibold text-paper/90">{children}</strong>,
    em: ({ children }) => <em className="italic text-paper/80">{children}</em>,
    del: ({ children }) => <del className="text-muted line-through">{children}</del>,
    code: ({ children, className }) =>
      /language-/.test(className ?? "") ? (
        <code className="block font-mono text-[11.5px] leading-relaxed text-paper/75">{children}</code>
      ) : (
        <code className="rounded bg-black/35 px-1.5 py-0.5 font-mono text-[11.5px] text-rec-400">{children}</code>
      ),
    pre: ({ children }) => (
      <pre className="selectable mt-3 overflow-x-auto rounded-xl border border-white/[0.06] bg-black/35 p-3">
        {children}
      </pre>
    ),
    blockquote: ({ children }) => (
      <blockquote className="mt-2 border-l-2 border-white/15 pl-3 text-paper/65">{children}</blockquote>
    ),
    hr: () => <hr className="my-4 border-white/[0.08]" />,
    table: ({ children }) => (
      <div className="mt-3 overflow-x-auto rounded-xl border border-white/[0.06]">
        <table className="w-full border-collapse text-left text-[11.5px]">{children}</table>
      </div>
    ),
    th: ({ children }) => (
      <th className="border-b border-white/[0.08] bg-white/[0.03] px-2.5 py-1.5 font-medium text-paper/80">
        {children}
      </th>
    ),
    td: ({ children }) => (
      <td className="border-b border-white/[0.045] px-2.5 py-1.5 text-paper/70">{children}</td>
    ),
    img: ({ src, alt }) => (
      <img
        src={typeof src === "string" ? src : undefined}
        alt={alt ?? ""}
        className="mt-3 max-h-80 max-w-full rounded-lg border border-white/[0.08]"
      />
    ),
    input: ({ type, checked }) =>
      type === "checkbox" ? (
        <input
          type="checkbox"
          checked={Boolean(checked)}
          readOnly
          disabled
          className="mr-1.5 translate-y-[0.5px] accent-rec-500"
        />
      ) : null,
  };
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
