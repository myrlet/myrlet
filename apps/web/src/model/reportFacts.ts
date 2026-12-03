import type { Nodes, PhrasingContent } from "mdast";
import { toString } from "mdast-util-to-string";
import remarkGfm from "remark-gfm";
import remarkParse from "remark-parse";
import { unified } from "unified";

const parser = unified().use(remarkParse).use(remarkGfm);

export interface ReportLink {
  /** Already validated as an absolute http(s) URL. */
  readonly url: string;
  readonly label: string;
}

export function safeHttpUrl(value: string): string | null {
  try {
    const url = new URL(value);
    return ["http:", "https:"].includes(url.protocol) ? url.href : null;
  } catch {
    return null;
  }
}

/**
 * Collect the explicit http(s) links in a GFM report, including reference
 * definitions, while ignoring code and raw HTML.
 */
export function readReportLinks(markdown: string): readonly ReportLink[] {
  const root = parser.parse(markdown);
  const definitions = new Map<string, string>();
  const links: ReportLink[] = [];

  function collect(node: Nodes): void {
    if (node.type === "definition") definitions.set(node.identifier, node.url);
    if ("children" in node) node.children.forEach(collect);
  }

  function linkUrl(node: PhrasingContent): string | null {
    const url =
      node.type === "link"
        ? node.url
        : node.type === "linkReference"
          ? definitions.get(node.identifier)
          : null;
    return url ? safeHttpUrl(url) : null;
  }

  function visit(node: Nodes): void {
    if (node.type === "code" || node.type === "html") return;
    if (node.type === "link" || node.type === "linkReference") {
      const url = linkUrl(node);
      if (url) links.push({ url, label: toString(node) });
    }
    if ("children" in node) node.children.forEach(visit);
  }

  collect(root);
  root.children.forEach(visit);
  return links;
}
