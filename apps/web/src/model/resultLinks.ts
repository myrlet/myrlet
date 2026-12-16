import { unified } from "unified";
import remarkParse from "remark-parse";
import remarkGfm from "remark-gfm";
import remarkRehype from "remark-rehype";

// Match ResultMarkdown, including GFM autolinks and reference definitions. Reading
// the anchor tree excludes examples in code blocks, raw HTML and image sources.
const parser = unified().use(remarkParse).use(remarkGfm).use(remarkRehype);

export function resultLinks(markdown: string): string[] {
  const tree = parser.runSync(parser.parse(markdown));
  const urls: string[] = [];
  function visit(node: (typeof tree.children)[number]) {
    if (node.type !== "element") return;
    const href = node.properties.href;
    if (node.tagName === "a" && typeof href === "string" && /^https?:\/\/github\.com\//i.test(href)) {
      urls.push(href);
    }
    node.children.forEach(visit);
  }
  tree.children.forEach(visit);
  return urls;
}
