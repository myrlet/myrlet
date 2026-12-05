/**
 * Shared Activity facts: filtering buckets, tool icons, previews, and the labels
 * that keep the timeline honest about what the Harness actually reported.
 *
 * Pure helpers only, so the views stay small and each rule is stated once.
 */

import type { LucideIcon } from "lucide-react";
import { Wrench } from "lucide-react";

import type { ActivityItem, TaskRecord } from "../../api/types";
import type { ActivityFilter } from "../../model/activityFilters";
import { ACTIVITY_STATUS_LABELS } from "../../format";

export const ACTIVITY_FILTERS: readonly { id: ActivityFilter; label: string }[] = [
  { id: "all", label: "全部" },
  { id: "errors", label: "错误" },
  { id: "toolCalls", label: "工具" },
  { id: "messages", label: "消息" },
  { id: "notifications", label: "通知" },
];

export function matchesFilter(item: ActivityItem, filter: ActivityFilter): boolean {
  switch (filter) {
    case "all":
      return true;
    case "errors":
      // Both Harness-level `error` items and tool calls reported with `isError`.
      return reportedError(item);
    case "toolCalls":
      return item.kind === "toolCall";
    case "messages":
      return item.kind === "message";
    case "notifications":
      return item.kind === "notification";
  }
}

/** Every tool keeps one neutral glyph: Activity never guesses what a call did. */
export function toolIcon(): LucideIcon {
  return Wrench;
}

export interface ToolPresentation {
  readonly kind: "bash" | "read" | "edit" | "write" | "unknown";
  readonly label: string;
  readonly target: string | null;
  readonly description: string | null;
  readonly command: string | null;
}

function parsedJson(text: string | null | undefined): unknown {
  if (text == null || text.trim() === "") return null;
  try {
    return JSON.parse(text) as unknown;
  } catch {
    return null;
  }
}

function parsedRecord(text: string | null | undefined): Record<string, unknown> | null {
  const parsed = parsedJson(text);
  return parsed !== null && typeof parsed === "object" && !Array.isArray(parsed)
    ? (parsed as Record<string, unknown>)
    : null;
}

function stringValue(value: unknown): string | null {
  return typeof value === "string" && value !== "" ? value : null;
}

/** The captured tool name, shortening verbose Codex `command_execution` for compact rows. */
export function toolDisplayName(item: ActivityItem): string {
  const name = item.name?.trim();
  if (name === undefined || name === "") return "工具调用";
  if (name.toLowerCase() === "command_execution") return "bash";
  return name;
}

/**
 * Strip common shell wrapper prefixes (e.g. `/usr/bin/bash -c "..."`) for
 * single-line collapsed previews only; expanded views still show the full command.
 */
export function compactCommandPreview(command: string | null | undefined): string | null {
  if (command == null) return null;
  let text = command.trim();
  const wrapped = text.match(/^(?:\/(?:usr\/)?bin\/)?(?:ba|z|da|a)?sh\s+-[a-zA-Z]*c\s+([\s\S]+)$/);
  if (wrapped) {
    let inner = wrapped[1].trim();
    if (
      (inner.startsWith('"') && inner.endsWith('"')) ||
      (inner.startsWith("'") && inner.endsWith("'"))
    ) {
      inner = inner.slice(1, -1).trim();
    }
    text = inner;
  }
  return firstLine(text);
}

/** Only an explicitly supplied string `description`, reduced to one line. */
function descriptionValue(record: Record<string, unknown> | null): string | null {
  return firstLine(stringValue(record?.description));
}

/**
 * A compact preview of the fields the protocol actually captures: a JSON string
 * input (Codex `command_execution`), an object `command`, a file path, or the
 * first `paths` entry. Anything else has no usable summary — the name stands alone.
 */
export function toolInputSummary(item: ActivityItem): string | null {
  const parsed = parsedJson(item.input);
  if (typeof parsed === "string") {
    return firstLine(parsed);
  }
  const record =
    parsed !== null && typeof parsed === "object" && !Array.isArray(parsed)
      ? (parsed as Record<string, unknown>)
      : null;
  if (record === null) {
    return null;
  }
  const paths = Array.isArray(record.paths)
    ? record.paths.filter((value): value is string => stringValue(value) !== null)
    : [];
  return (
    firstLine(stringValue(record.command)) ??
    firstLine(stringValue(record.file_path)) ??
    firstLine(stringValue(record.path)) ??
    firstLine(paths[0])
  );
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
  if (name === "bash" || name === "shell" || name === "exec_command" || name === "command_execution") {
    const parsed = parsedJson(item.input);
    const rawCommand =
      (typeof parsed === "string" ? stringValue(parsed) : null) ??
      stringValue(record?.command) ??
      stringValue(record?.cmd);
    return {
      kind: "bash",
      label: toolDisplayName(item),
      target: rawCommand,
      description: descriptionValue(record),
      command: rawCommand,
    };
  }
  if (name === "read") {
    return {
      kind: "read",
      label: toolDisplayName(item),
      target: stringValue(record?.file_path) ?? stringValue(record?.path),
      description: descriptionValue(record),
      command: null,
    };
  }
  if (name === "edit" || name === "multiedit") {
    const paths = Array.isArray(record?.paths)
      ? record.paths.filter((value): value is string => typeof value === "string")
      : [];
    return {
      kind: "edit",
      label: toolDisplayName(item),
      target: stringValue(record?.file_path) ?? stringValue(record?.path) ?? paths[0] ?? null,
      description: descriptionValue(record),
      command: null,
    };
  }
  if (name === "write") {
    const paths = Array.isArray(record?.paths)
      ? record.paths.filter((value): value is string => typeof value === "string")
      : [];
    return {
      kind: "write",
      label: toolDisplayName(item),
      target: stringValue(record?.file_path) ?? stringValue(record?.path) ?? paths[0] ?? null,
      description: descriptionValue(record),
      command: null,
    };
  }
  return {
    kind: "unknown",
    label: toolDisplayName(item),
    target: null,
    description: descriptionValue(record),
    command: null,
  };
}

/** Longest prompt/message preview kept inline; the full value is in the title. */
const PREVIEW_CHARS = 400;
/** Longest single-line preview kept for a collapsed tool-call row. */
export const ROW_PREVIEW_CHARS = 90;

export function preview(text: string | null | undefined): string | null {
  if (text == null || text === "") {
    return null;
  }
  return text.length > PREVIEW_CHARS ? `${text.slice(0, PREVIEW_CHARS)}…` : text;
}

/** First non-empty line of a tool input/output, trimmed for the compact row. */
export function firstLine(text: string | null | undefined): string | null {  if (text == null) {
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
    case "message":
      return "消息";
    case "error":
      return "错误";
    case "notification":
      return "通知";
    case "toolCall":
      return toolDisplayName(item);
  }
}

/** What the compact row says about a call whose output is not there. */
export function missingOutputNote(item: ActivityItem): string | null {
  if (item.kind !== "toolCall" || item.output != null) {
    return null;
  }
  switch (item.status) {
    case "running":
      return "尚未产生输出：执行器仍在进行此调用。";
    case "completed":
      return "执行器报告此调用已结束，未产生输出。";
    default:
      return "未记录此调用的输出。";
  }
}

export function toolStatusLabel(item: ActivityItem): string | null {
  if (item.kind !== "toolCall" || item.status == null) {
    return null;
  }
  return ACTIVITY_STATUS_LABELS[item.status];
}

export function reportedError(item: ActivityItem): boolean {
  return item.kind === "error" || (item.kind === "toolCall" && item.isError === true);
}

/** First-line error preview for collapsed error rows (Harness `error` uses `text`, tools use `output`). */
export function activityErrorSummary(item: ActivityItem): string {
  if (item.kind === "error") {
    return firstLine(item.text) ?? "未记录错误内容";
  }
  return firstLine(item.output) ?? "未记录输出";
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

function sanitizeFilenameSegment(value: string): string {
  const cleaned = value
    .trim()
    .replace(/[^a-zA-Z0-9._-]+/g, "-")
    .replace(/^-+|-+$/g, "");
  return cleaned === "" ? "unknown" : cleaned;
}

/**
 * Deterministic, filesystem-safe download filename for a Task's raw stdout archive:
 * `myrlet-<workerId>-<taskId>-<harnessKind>-<UTC timestamp>.jsonl`.
 */
export function archiveDownloadFilename(task: TaskRecord, nowMs = Date.now()): string {
  const workerId = sanitizeFilenameSegment(task.claimedWorkerId ?? "unclaimed");
  const taskId = sanitizeFilenameSegment(task.id);
  const harnessKind = sanitizeFilenameSegment(
    task.run?.executorKind ?? task.executorKind ?? "unknown",
  );
  const timestamp = new Date(nowMs)
    .toISOString()
    .replace(/[-:]/g, "")
    .replace(/\.\d{3}Z$/, "Z");
  return `myrlet-${workerId}-${taskId}-${harnessKind}-${timestamp}.jsonl`;
}
