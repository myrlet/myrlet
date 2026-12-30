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

import { Children, createContext, useContext, useEffect, useMemo, useRef, useState, type ComponentPropsWithoutRef, type ReactNode } from "react";
import { Copy, ExternalLink } from "lucide-react";
import Markdown, { type Components, type ExtraProps } from "react-markdown";
import remarkGfm from "remark-gfm";

const REMARK_PLUGINS = [remarkGfm];

export interface ResultMarkdownProps {
  readonly documentMode?: boolean;
  readonly markdown: string;
  readonly compactGitHubLinks?: boolean;
  readonly renderText?: (text: string) => ReactNode;
  readonly onCopyText?: (label: string, text: string) => void;
  readonly onSections?: (sections: HTMLElement[]) => void;
}

// Make the rendered column names available beside each value in the narrow layout.
// The original table, header associations, links and selectable text stay intact.
function labelWideTable(table: HTMLTableElement | null, minimum = 5) {
  const headers = table?.tHead?.rows[0]?.cells;
  if (!table || !headers || headers.length < minimum) return;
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
  labelWideTable(table, port.closest(".docs-table") ? 4 : 5);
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

function documentHeading(Tag: "h1" | "h2" | "h3" | "h4" | "h5" | "h6") {
  return function Heading({ children, node }: ExtraProps & { children?: ReactNode }) {
    return <Tag data-source={node?.position?.start.offset} tabIndex={-1}>{children}</Tag>;
  };
}

const documentHeadings = {
  h1: documentHeading("h1"), h2: documentHeading("h2"), h3: documentHeading("h3"),
  h4: documentHeading("h4"), h5: documentHeading("h5"), h6: documentHeading("h6"),
};

function DocumentTable({ children }: { children?: ReactNode }) {
  const [grid, setGrid] = useState(false);
  return <div className="docs-table" data-grid={grid || undefined}>
    <button type="button" onClick={() => setGrid(!grid)}>{grid ? "Show cards" : "Show table"}</button>
    <div className="result-table-scroll">
      <table ref={prepareTable}>{children}</table>
    </div>
  </div>;
}

interface MarkdownRenderContextValue {
  readonly documentMode?: boolean;
  readonly compactGitHubLinks?: boolean;
  readonly onCopyText?: (label: string, text: string) => void;
}

const MarkdownRenderContext = createContext<MarkdownRenderContextValue>({});

function PlainTable({ children }: { children?: ReactNode }) {
  return (
    <div className="result-table-scroll">
      <table ref={prepareTable}>{children}</table>
    </div>
  );
}

function MarkdownPre({ children, node }: ExtraProps & { children?: ReactNode }) {
  const { documentMode, onCopyText } = useContext(MarkdownRenderContext);
  if (documentMode && onCopyText) {
    const code = node?.children[0];
    const classes = code?.type === "element" ? code.properties.className : null;
    const lang = Array.isArray(classes) && classes.find(name => String(name).startsWith("language-"));
    return <div className="docs-code">
      <div><span>{lang ? String(lang).slice(9) : "Text"}</span>
        <button type="button" aria-label="Copy code" onClick={event => {
          const text = event.currentTarget.parentElement?.nextElementSibling?.textContent;
          if (text) onCopyText("code", text.replace(/\n$/, ""));
        }}><Copy size={14} aria-hidden />Copy</button>
      </div>
      <pre>{children}</pre>
    </div>;
  }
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
}

function MarkdownCode({ children, className }: ComponentPropsWithoutRef<"code">) {
  const short = typeof children === "string" && children.length <= 24 && !children.includes("\n");
  return (
    <code className={className} data-short={short || undefined}>
      {children}
    </code>
  );
}

function MarkdownTh({ children, node: _node, ...props }: ExtraProps & ComponentPropsWithoutRef<"th">) {
  return <th {...props} scope="col">{children}</th>;
}

function MarkdownTd({ children, node: _node, ...props }: ExtraProps & ComponentPropsWithoutRef<"td">) {
  return <td {...props} data-short={typeof children === "string" && children.length <= 24 || undefined}><span>{children}</span></td>;
}

function MarkdownLink({ href, children }: ComponentPropsWithoutRef<"a">) {
  const { compactGitHubLinks } = useContext(MarkdownRenderContext);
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
}

function MarkdownImg({ alt }: ComponentPropsWithoutRef<"img">) {
  return <span className="result-markdown-image-alt">[image: {alt ?? "untitled"}]</span>;
}

const BASE_COMPONENTS: Components = {
  pre: MarkdownPre,
  code: MarkdownCode,
  th: MarkdownTh,
  td: MarkdownTd,
  table: PlainTable,
  a: MarkdownLink,
  img: MarkdownImg,
};

const DOC_COMPONENTS: Components = {
  ...BASE_COMPONENTS,
  ...documentHeadings,
  table: DocumentTable,
};

const INLINE_BASE_COMPONENTS: Components = {
  ...BASE_COMPONENTS,
  ...inlineComponents,
};

const INLINE_DOC_COMPONENTS: Components = {
  ...DOC_COMPONENTS,
  ...inlineComponents,
};

export default function ResultMarkdown({ markdown, documentMode, onSections, onCopyText, renderText, compactGitHubLinks }: ResultMarkdownProps) {
  const root = useRef<HTMLDivElement>(null);
  const renderCtx = useMemo(
    () => ({ documentMode, compactGitHubLinks, onCopyText }),
    [documentMode, compactGitHubLinks, onCopyText],
  );
  const components = renderText
    ? (documentMode ? INLINE_DOC_COMPONENTS : INLINE_BASE_COMPONENTS)
    : (documentMode ? DOC_COMPONENTS : BASE_COMPONENTS);
  useEffect(() => {
    if (onSections && root.current) {
      if (documentMode) {
        onSections(Array.from(root.current.querySelectorAll<HTMLElement>(":scope > [data-source]")));
        return;
      }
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
  }, [markdown, onSections, documentMode]);
  return (
    <div className="result-markdown" ref={root}>
      <MarkdownRenderContext.Provider value={renderCtx}>
      <TextRenderer.Provider value={renderText}>
      <Markdown
        skipHtml
        remarkPlugins={REMARK_PLUGINS}
        components={components}
      >
        {markdown}
      </Markdown>
      </TextRenderer.Provider>
      </MarkdownRenderContext.Provider>
    </div>
  );
}

/** Only absolute http(s) and mailto links are followed; everything else is text. */
function isSafeHref(href: string): boolean {
  return /^(https?:\/\/|mailto:)/i.test(href.trim());
}
