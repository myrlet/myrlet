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
  readonly status?: string;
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
  // Accept either a resource/status row or a two-column field table with one resource.
  const states = new Map<string, Set<string>>();
  function record(href: string, value: string) {
    const label = value.trim();
    if (!label || label.length > 100) return;
    const prior = states.get(href) ?? new Set<string>();
    prior.add(label); states.set(href, prior);
  }
  for (const table of root.children) {
    if (table.type !== 'table') continue;
    const [head,...rows] = table.children;
    const statusColumn = head.children.findIndex(cell => /^(?:status|state|状态)$/i.test(toString(cell).trim()));
    if (statusColumn >= 0) {
      for (const row of rows) {
        const urls = row.children.flatMap((cell,i) => i === statusColumn ? [] : cell.children.map(linkUrl).filter((value):value is string => !!value));
        if (urls.length === 1 && row.children[statusColumn]) record(urls[0], toString(row.children[statusColumn]));
      }
    } else if (head.children.length === 2 && /^(?:field|key|字段)$/i.test(toString(head.children[0]).trim())) {
      const urls = rows.flatMap(row => /^(?:pr(?: url)?|mr(?: url)?|pull request|issue|artifact|resource|交付物)$/i.test(toString(row.children[0]).trim()) ? row.children[1]?.children.map(linkUrl).filter((value):value is string=>!!value) ?? [] : []);
      if (urls.length !== 1) continue;
      for (const row of rows) if (/^(?:status|state|状态)$/i.test(toString(row.children[0]).trim()) && row.children[1]) record(urls[0], toString(row.children[1]));
    }
  }
  return links.map(link => {const values=states.get(link.url); return values?.size === 1 ? {...link,status:[...values][0]} : link;});
}
