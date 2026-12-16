/**
 * Read-only rendering of the latest Harness-written Markdown result.
 *
 * Text only: headings, lists, tables, fenced code, and links render through
 * `react-markdown` + `remark-gfm`. Raw HTML is never rendered, images are not
 * fetched (markdown image syntax shows its alt text instead), and every link
 * opens in a new tab without leaking the referrer. The text is a fact from the
 * Hub, never a verdict.
 */

import { useEffect, useRef } from "react";
import { ExternalLink } from "lucide-react";
import Markdown from "react-markdown";
import remarkGfm from "remark-gfm";

export interface ResultMarkdownProps {
  readonly markdown: string;
  readonly onSections?: (sections: HTMLElement[]) => void;
  readonly onLinks?: (hrefs: string[]) => void;
}

export default function ResultMarkdown({ markdown, onLinks, onSections }: ResultMarkdownProps) {
  const root = useRef<HTMLDivElement>(null);
  useEffect(() => {
    // Collect only rendered links. Code samples, raw HTML and image sources stay out of the strip.
    if (onLinks && root.current) {
      onLinks(Array.from(root.current.querySelectorAll<HTMLAnchorElement>("a[href]"), (link) => link.href));
    }
    if (onSections && root.current) {
      const headings = Array.from(root.current.querySelectorAll<HTMLElement>(":scope > :is(h1,h2,h3)"));
      for (const level of ["H1", "H2", "H3"]) {
        const sections = headings.filter(heading => heading.tagName === level && heading.textContent?.trim());
        if (sections.length >= 2) {
          onSections(sections);
          return;
        }
      }
      onSections([]);
    }
  }, [markdown, onLinks, onSections]);
  return (
    <div className="result-markdown" ref={root}>
      <Markdown
        skipHtml
        remarkPlugins={[remarkGfm]}
        components={{
          code({ children, className }) {
            const short = typeof children === "string" && children.length <= 24 && !children.includes("\n");
            return (
              <code className={className} data-short={short || undefined}>
                {children}
              </code>
            );
          },
          // Keep wide tables inside the reading pane.
          table({ children }) {
            return (
              <div className="result-table-scroll">
                <table>{children}</table>
              </div>
            );
          },
          a({ href, children }) {
            const target = typeof href === "string" ? href : undefined;
            if (target === undefined || !isSafeHref(target)) {
              return <span>{children}</span>;
            }
            return (
              <a href={target} target="_blank" rel="noreferrer noopener">
                {children}
                <ExternalLink size={11} aria-hidden="true" />
              </a>
            );
          },
          img({ alt }) {
            return <span className="result-markdown-image-alt">[image: {alt ?? "untitled"}]</span>;
          },
        }}
      >
        {markdown}
      </Markdown>
    </div>
  );
}

/** Only absolute http(s) and mailto links are followed; everything else is text. */
function isSafeHref(href: string): boolean {
  return /^(https?:\/\/|mailto:)/i.test(href.trim());
}
