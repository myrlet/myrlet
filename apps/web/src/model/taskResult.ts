/**
 * Result presence, in one place.
 *
 * Hub stores `resultMarkdown` together with `resultSha256`; an empty or
 * whitespace-only Markdown body is not a readable Result. The SHA never
 * fabricates a body, so the presence check is the trimmed body alone.
 */

export function hasResultMarkdown(markdown: string | null | undefined): boolean {
  return markdown !== null && markdown !== undefined && markdown.trim() !== "";
}

export function hasResult(task: {
  readonly resultMarkdown: string | null;
}): boolean {
  return hasResultMarkdown(task.resultMarkdown);
}
