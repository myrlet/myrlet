/**
 * Bounded text and tool-input previews for collapsed Activity rows, search
 * batches and tooltips. The expanded body keeps the complete input.
 */

import type { ActivityItem } from "../../../api/types";

/** Longest inline message preview. */
const PREVIEW_CHARS = 400;

/** First non-empty line of text; CSS handles visual overflow naturally. */
export function firstLine(text: string | null | undefined): string | null {
  if (text == null) return null;
  const line = text
    .split(/\r?\n/)
    .map((part) => part.trim())
    .find((part) => part !== "");
  return line ?? null;
}

/** Bound one inline text value to the shared preview length. */
export function preview(text: string | null | undefined): string | null {
  if (text == null || text === "") return null;
  return text.length > PREVIEW_CHARS ? `${text.slice(0, PREVIEW_CHARS)}…` : text;
}

/** Tool input for a generic call, pretty-printed when it is structured JSON. */
export function structuredInput(input: unknown): string | null {
  if (input == null) return null;
  if (typeof input === "string") return input;
  try {
    return JSON.stringify(input, null, 2);
  } catch {
    return String(input);
  }
}

// Keep directory setup from obscuring the command. This is a display excerpt,
// never an interpretation of which part of a compound command succeeded.
function commandPreview(value: string): string | null {
  const command = value.trim().replace(/^(?:\/[^\s/]+)*\/(?:ba|z)?sh -l?c (['"])([\s\S]+)\1$/, "$2");
  const body = command.replace(/^cd[ \t]+(?:"[^"\n]+"|'[^'\n]+'|[^\s;&|]+)[ \t]*(?:&&|;|\r?\n)\s*/, "");
  return firstLine(body) ?? firstLine(command);
}

/** Report only observed names, in first-seen order. Never include shell arguments. */
export function batchPreview(items: readonly ActivityItem[], kind: "read" | "shell") {
  const names = new Set<string>();
  for (const item of items) {
    if (item.kind !== "toolCall") continue;
    const input = item.data.input;
    if (!input || typeof input !== "object") continue;
    const fields = input as Record<string, unknown>;
    const value = kind === "read" ? fields.file_path ?? fields.path : fields.command ?? fields.cmd;
    if (typeof value !== "string") continue;
    const name = kind === "read" ? firstLine(value)?.split(/[\\/]/).at(-1)
      : commandPreview(value)?.match(/^(?:[\w.-]+\/|\/)*([\w.-]+)(?=\s|$|[;|&])/)?.[1];
    if (name) names.add(name);
    if (names.size === 4) break;
  }
  return [...names].slice(0, 3).join(" · ") + (names.size > 3 ? " …" : "");
}

/**
 * Tool input on one bounded line for collapsed previews and their tooltip; the expanded body
 * keeps the complete `structuredInput`.
 */
export function compactInput(input: unknown): string | null {
  if (input == null) return null;
  if (typeof input === "string") return preview(firstLine(input));
  // Use a readable value when present. Other structured inputs keep their JSON preview.
  if (typeof input === "object" && !Array.isArray(input)) {
    const fields = input as Record<string, unknown>;
    for (const key of ["description", "command", "cmd", "file_path", "path", "pattern", "query", "url"]) {
      const value = fields[key];
      if (typeof value !== "string" || !value.trim()) continue;
      if (key === "command" || key === "cmd") return preview(commandPreview(value));
      const line = firstLine(value);
      if ((key === "path" || key === "file_path") && line && line.length > 44) {
        const parts = line.split(/[\\/]/);
        const file = parts.at(-1);
        if (file && parts.length > 3) return preview(`${file} · …/${parts.slice(-3, -1).join("/")}/`);
      }
      return preview(line);
    }
  }
  try {
    return preview(firstLine(JSON.stringify(input)));
  } catch {
    return preview(firstLine(String(input)));
  }
}
