import { IconButton } from "../shared/ui/Button";
import "../styles/result-markdown.css";
import { githubLabel } from "../model/triage";
/**
 * Read-only rendering of the latest Harness-written Markdown result.
 *
 * Text only: headings, lists, tables, fenced code, and links render through
 * `react-markdown` + `remark-gfm`. Raw HTML is never rendered, images are not
 * fetched (markdown image syntax shows its alt text instead), and every link
 * opens in a new tab without leaking the referrer. The text is a fact from the
 * Hub, never a verdict.
 */

import { Children, createContext, useContext, useEffect, useRef, type ReactNode } from "react";
import { Copy, ExternalLink } from "lucide-react";
import Markdown from "react-markdown";
import remarkGfm from "remark-gfm";

export interface ResultMarkdownProps {
  readonly markdown: string;
  readonly compactGitHubLinks?: boolean;
  readonly renderText?: (text: string) => ReactNode;
  readonly onCopyText?: (label: string, text: string) => void;
  readonly onSections?: (sections: HTMLElement[]) => void;
}

// Make the rendered column names available beside each value in the narrow layout.
// The original table, header associations, links and selectable text stay intact.
function labelWideTable(table: HTMLTableElement | null) {
  const headers = table?.tHead?.rows[0]?.cells;
  if (!table || !headers || headers.length < 5) return;
  const labels = Array.from(headers, cell => cell.textContent?.trim());
  if (labels.some(label => !label) || table.tHead?.querySelector("a")) return;
  table.classList.add("result-wide-table");
  for (const row of table.tBodies[0]?.rows ?? []) {
    for (const cell of row.cells) cell.dataset.column = labels[cell.cellIndex];
  }
}

// Only pin a row label when most of the visible width remains for values.
function prepareTable(table: HTMLTableElement | null) {
  const port = table?.parentElement;
  const first = table?.tHead?.rows[0]?.cells[0];
  if (!table || !port || !first) return;
  labelWideTable(table);
  const updateEdge = () => {
    port.dataset.scrollEnd = String(port.scrollLeft + port.clientWidth >= port.scrollWidth - 2);
  };
  const measure = () => {
    const overflow = port.scrollWidth > port.clientWidth + 2;
    const width = first.offsetWidth;
    const pin = overflow && width > 0 && width <= port.clientWidth * 0.4;
    port.toggleAttribute("data-frozen", pin);
    port.style.scrollPaddingInlineStart = pin ? `${width}px` : "";
    if (overflow) port.tabIndex = 0;
    else port.removeAttribute("tabindex");
    updateEdge();
  };
  const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(measure);
  observer?.observe(port);
  observer?.observe(table);
  observer?.observe(first);
  measure();
  port.addEventListener("scroll", updateEdge, { passive: true });
  return () => {
    observer?.disconnect();
    port.removeEventListener("scroll", updateEdge);
  };
}

// Stable element types keep focus on interactive mentions through live updates.
const TextRenderer = createContext<ResultMarkdownProps["renderText"]>(undefined);
function inlineElement(Tag: "p" | "li" | "strong" | "em" | "h1" | "h2" | "h3") {
  return function Inline({ children }: { children?: ReactNode }) {
    const render = useContext(TextRenderer);
    return <Tag>{Children.map(children, child => typeof child === "string" && render ? render(child) : child)}</Tag>;
  };
}
const inlineComponents = {
  p: inlineElement("p"), li: inlineElement("li"), strong: inlineElement("strong"), em: inlineElement("em"),
  h1: inlineElement("h1"), h2: inlineElement("h2"), h3: inlineElement("h3"),
};

export default function ResultMarkdown({ markdown, onSections, onCopyText, renderText, compactGitHubLinks }: ResultMarkdownProps) {
  const root = useRef<HTMLDivElement>(null);
  useEffect(() => {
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
  }, [markdown, onSections]);
  return (
    <div className="result-markdown" ref={root}>
      <TextRenderer.Provider value={renderText}>
      <Markdown
        skipHtml
        remarkPlugins={[remarkGfm]}
        components={{
          ...(renderText && inlineComponents),
          pre({ children }) {
            if (!onCopyText) return <pre>{children}</pre>;
            return (
              <div className="result-code">
                <pre>{children}</pre>
                <IconButton title="Copy code" label="Copy code"
                  onClick={event => {
                    // Markdown adds a final newline to code blocks. Never copy a soft wrap.
                    const code = event.currentTarget.previousElementSibling?.textContent;
                    if (code) onCopyText("code", code.replace(/\n$/, ""));
                  }}>
                  <Copy size={14} aria-hidden />
                </IconButton>
              </div>
            );
          },
          code({ children, className }) {
            const short = typeof children === "string" && children.length <= 24 && !children.includes("\n");
            return (
              <code className={className} data-short={short || undefined}>
                {children}
              </code>
            );
          },
          th({ children, node: _node, ...props }) {
            return <th {...props} scope="col">{children}</th>;
          },
          td({ children, node: _node, ...props }) {
            return <td {...props} data-short={typeof children === "string" && children.length <= 24 || undefined}><span>{children}</span></td>;
          },
          // Keep wide tables inside the reading pane.
          table({ children }) {
            return (
              <div className="result-table-scroll">
                <table ref={prepareTable}>{children}</table>
              </div>
            );
          },
          a({ href, children }) {
            const target = typeof href === "string" ? href : undefined;
            if (target === undefined || !isSafeHref(target)) {
              return <span>{children}</span>;
            }
            const label = compactGitHubLinks && typeof children === "string" && children === target ? githubLabel(target) : undefined;
            return (
              <a href={target} target="_blank" rel="noreferrer noopener" className={label ? "github-ref" : undefined}
                title={label ? target : undefined}>
                {label ?? children}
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
      </TextRenderer.Provider>
    </div>
  );
}

/** Only absolute http(s) and mailto links are followed; everything else is text. */
function isSafeHref(href: string): boolean {
  return /^(https?:\/\/|mailto:)/i.test(href.trim());
}
