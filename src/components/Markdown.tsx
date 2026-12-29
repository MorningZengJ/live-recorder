import ReactMarkdown, { type Components } from "react-markdown";
import remarkGfm from "remark-gfm";

export function MarkdownContent({
  children,
  openLink,
}: {
  children: string;
  openLink: (href?: string | null) => void;
}) {
  return (
    <ReactMarkdown remarkPlugins={[remarkGfm]} components={createMarkdownComponents(openLink)}>
      {children}
    </ReactMarkdown>
  );
}

export function createMarkdownComponents(
  openLink: (href?: string | null) => void,
): Components {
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
