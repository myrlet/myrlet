/**
 * Result presence, in one place.
 *
 * The Deliverable's Result holds Markdown together with its digest; an empty or
 * whitespace-only Markdown body is not a readable Result. The SHA never
 * fabricates a body, so the presence check is the trimmed body alone.
 */

import type { Deliverable } from "../api/types";

export function hasResultMarkdown(markdown: string | null | undefined): boolean {
  return markdown !== null && markdown !== undefined && markdown.trim() !== "";
}

export function hasResult(task: { readonly deliverable: Deliverable }): boolean {
  const result = task.deliverable.result;
  return result !== null && hasResultMarkdown(result.markdown);
}
