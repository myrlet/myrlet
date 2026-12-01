/**
 * Shared Activity facts: filtering buckets, tool icons, previews, and the labels
 * that keep the timeline honest about what the Harness actually reported.
 *
 * Pure helpers only, so the views stay small and each rule is stated once.
 */

import type { LucideIcon } from "lucide-react";
import { FilePlus2, FileText, PenLine, Search, Terminal, Wrench } from "lucide-react";

import type { ActivityItem } from "../../api/types";
import { ACTIVITY_STATUS_LABELS } from "../../format";

export type ActivityFilter = "all" | "errors" | "toolCalls";

export const ACTIVITY_FILTERS: readonly { id: ActivityFilter; label: string }[] = [
  { id: "all", label: "All" },
  { id: "errors", label: "Errors only" },
  { id: "toolCalls", label: "Tool calls" },
];

export function matchesFilter(item: ActivityItem, filter: ActivityFilter): boolean {
  switch (filter) {
    case "all":
      return true;
    case "errors":
      // The Harness's own `isError` report; never inferred from the Task state.
      return item.isError === true;
    case "toolCalls":
      return item.kind === "toolCall";
  }
}

/** The tool icon that names a call's kind at a glance. */
export function toolIcon(name: string | null | undefined): LucideIcon {
  switch ((name ?? "").toLowerCase()) {
    case "bash":
    case "shell":
      return Terminal;
    case "read":
      return FileText;
    case "edit":
    case "multiedit":
      return PenLine;
    case "write":
      return FilePlus2;
    case "grep":
    case "glob":
      return Search;
    default:
      return Wrench;
  }
}

export interface ToolPresentation {
  readonly kind: "bash" | "read" | "edit" | "write" | "unknown";
  readonly label: string;
  readonly target: string | null;
  readonly description: string | null;
  readonly command: string | null;
}

function parsedRecord(text: string | null | undefined): Record<string, unknown> | null {
  if (text == null || text.trim() === "") return null;
  try {
    const parsed: unknown = JSON.parse(text);
    return parsed !== null && typeof parsed === "object" && !Array.isArray(parsed)
      ? (parsed as Record<string, unknown>)
      : null;
  } catch {
    return null;
  }
}

function stringValue(value: unknown): string | null {
  return typeof value === "string" && value !== "" ? value : null;
}

export function shortenPath(path: string, limit = 72): string {
  if (path.length <= limit) return path;
  const slash = path.lastIndexOf("/");
  const file = slash >= 0 ? path.slice(slash + 1) : path;
  const prefixLength = Math.max(12, Math.floor((limit - file.length - 3) / 2));
  return `${path.slice(0, prefixLength)}…${path.slice(-Math.max(file.length, limit - prefixLength - 1))}`;
}

export function targetSummary(path: string | null): string | null {
  if (path === null) return null;
  const slash = path.lastIndexOf("/");
  if (slash < 0) return path;
  const file = path.slice(slash + 1);
  const parent = path.slice(0, slash);
  const parentParts = parent.split("/").filter(Boolean);
  const parentTail = parentParts.slice(-2).join("/");
  return parentTail === "" ? file : `${file} · ${parentTail}`;
}

export function toolPresentation(item: ActivityItem): ToolPresentation {
  const name = (item.name ?? "").toLowerCase();
  const record = parsedRecord(item.input);
  if (name === "bash" || name === "shell") {
    return {
      kind: "bash",
      label: item.name ?? "Bash",
      target: stringValue(record?.command),
      description: stringValue(record?.description),
      command: stringValue(record?.command),
    };
  }
  if (name === "read") {
    return {
      kind: "read",
      label: "Read",
      target: stringValue(record?.file_path),
      description: null,
      command: null,
    };
  }
  if (name === "edit" || name === "multiedit") {
    const paths = Array.isArray(record?.paths)
      ? record.paths.filter((value): value is string => typeof value === "string")
      : [];
    return {
      kind: "edit",
      label: "Edit",
      target: stringValue(record?.file_path) ?? paths[0] ?? null,
      description: null,
      command: null,
    };
  }
  if (name === "write") {
    const paths = Array.isArray(record?.paths)
      ? record.paths.filter((value): value is string => typeof value === "string")
      : [];
    return {
      kind: "write",
      label: "Write",
      target: stringValue(record?.file_path) ?? paths[0] ?? null,
      description: null,
      command: null,
    };
  }
  return {
    kind: "unknown",
    label: item.name ?? "Tool call",
    target: null,
    description: null,
    command: null,
  };
}

/** Longest prompt/message preview kept inline; the full value is in the title. */
const PREVIEW_CHARS = 400;
/** Longest single-line preview for a collapsed tool-call row. */
const ROW_PREVIEW_CHARS = 90;

export function preview(text: string | null | undefined): string | null {
  if (text == null || text === "") {
    return null;
  }
  return text.length > PREVIEW_CHARS ? `${text.slice(0, PREVIEW_CHARS)}…` : text;
}

/** First non-empty line of a tool input/output, trimmed for the compact row. */
export function firstLine(text: string | null | undefined): string | null {
  if (text == null) {
    return null;
  }
  const line = text
    .split(/\r?\n/)
    .map((part) => part.trim())
    .find((part) => part !== "");
  if (line === undefined) {
    return null;
  }
  return line.length > ROW_PREVIEW_CHARS ? `${line.slice(0, ROW_PREVIEW_CHARS)}…` : line;
}

export function activityLabel(item: ActivityItem): string {
  switch (item.kind) {
    case "prompt":
      return "Startup prompt";
    case "message":
      return "Message";
    case "toolCall":
      return item.name ?? "Tool call";
  }
}

/** What the compact row says about a call whose output is not there. */
export function missingOutputNote(item: ActivityItem): string | null {
  if (item.kind !== "toolCall" || item.output != null) {
    return null;
  }
  switch (item.status) {
    case "running":
      return "No output yet: the Harness has not finished this call.";
    case "completed":
      return "The Harness reported this call ended without output.";
    default:
      return "No output was captured for this call.";
  }
}

export function toolStatusLabel(item: ActivityItem): string | null {
  if (item.kind !== "toolCall" || item.status == null) {
    return null;
  }
  return ACTIVITY_STATUS_LABELS[item.status];
}

export function reportedError(item: ActivityItem): boolean {
  return item.kind === "toolCall" && item.isError === true;
}

/** Case-insensitive match over the captured text and tool name only. */
export function matchesSearch(item: ActivityItem, query: string): boolean {
  if (query === "") {
    return true;
  }
  const needle = query.toLowerCase();
  return [item.name, item.text, item.input, item.output].some(
    (value) => typeof value === "string" && value.toLowerCase().includes(needle),
  );
}
