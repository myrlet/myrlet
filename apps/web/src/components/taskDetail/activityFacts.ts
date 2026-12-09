/**
 * Shared Activity facts: filtering buckets, labels, previews, and the small typed
 * accessors that keep each kind's renderer honest about what the Harness actually reported.
 *
 * Pure helpers only. Activity is never a verdict: a missing field stays unknown, an `isError`
 * report stays on its call, and nothing is inferred from the Task's final status.
 */

import type { LucideIcon } from "lucide-react";
import {
  AlertCircle,
  Bell,
  Brain,
  FileDiff,
  FileText,
  Info,
  MessagesSquare,
  SquareTerminal,
  Timer,
  Wrench,
} from "lucide-react";

import type {
  ActivityItem,
  ActivityKind,
  ActivityStatus,
  CommandData,
  FileChange,
  ReasoningData,
} from "../../api/types";
import { isOmitted } from "../../api/types";
import type { ActivityFilter } from "../../model/activityFilters";
import { ACTIVITY_STATUS_LABELS } from "../../format";

export const ACTIVITY_FILTERS: readonly { id: ActivityFilter; label: string }[] = [
  { id: "all", label: "All" },
  { id: "errors", label: "Errors" },
  { id: "toolCalls", label: "Tools" },
  { id: "messages", label: "Messages" },
  { id: "notifications", label: "Notifications" },
];

/** The four tool-shaped kinds share the `tools` filter bucket. */
export function isToolKind(kind: ActivityKind): boolean {
  return (
    kind === "command" ||
    kind === "fileRead" ||
    kind === "fileChange" ||
    kind === "toolCall"
  );
}

/** The lifecycle status of an item, if its kind carries one. */
export function itemStatus(item: ActivityItem): ActivityStatus | null {
  if (isOmitted(item.data)) return null;
  switch (item.kind) {
    case "message":
    case "reasoning":
    case "command":
    case "fileRead":
    case "fileChange":
    case "toolCall":
    case "backgroundTask":
      return item.data.status;
    default:
      return null;
  }
}

/** Whether a tool-shaped item explicitly reported an error. */
export function isToolError(item: ActivityItem): boolean {
  if (isOmitted(item.data)) return false;
  switch (item.kind) {
    case "command":
    case "fileRead":
    case "fileChange":
    case "toolCall":
      return item.data.isError === true;
    default:
      return false;
  }
}

/** A Harness-level error or a tool-shaped item whose call reported an error. */
export function reportedError(item: ActivityItem): boolean {
  return item.kind === "error" || isToolError(item);
}

export function matchesFilter(item: ActivityItem, filter: ActivityFilter): boolean {
  switch (filter) {
    case "all":
      return true;
    case "errors":
      return reportedError(item);
    case "toolCalls":
      return isToolKind(item.kind);
    case "messages":
      return item.kind === "message";
    case "notifications":
      return item.kind === "notification";
  }
}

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

export function preview(text: string | null | undefined): string | null {
  if (text == null || text === "") return null;
  return text.length > PREVIEW_CHARS ? `${text.slice(0, PREVIEW_CHARS)}…` : text;
}

/**
 * Strip common shell wrapper prefixes (e.g. `/usr/bin/bash -c "..."`) for single-line
 * collapsed previews only; expanded views still show the full command.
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
  // Strip leading `cd <dir> &&` working-directory boilerplate in single-line previews only.
  text = text.replace(/^cd\s+(?:"[^"]+"|'[^']+'|\S+)\s*&&\s*/, "");
  return firstLine(text);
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

export function basename(path: string): string {
  const slash = path.lastIndexOf("/");
  return slash >= 0 ? path.slice(slash + 1) : path;
}

/** A one-based requested line range, e.g. `L10–29` or `L10+`. */
export function lineRange(
  startLine: number | null | undefined,
  lineLimit: number | null | undefined,
): string | null {
  if (startLine == null && lineLimit == null) return null;
  const start = startLine ?? 1;
  if (lineLimit == null) return `L${start}`;
  if (lineLimit <= 0) return `L${start}`;
  return `L${start}–${start + lineLimit - 1}`;
}

export function formatDuration(durationMs: number | null | undefined): string | null {
  if (durationMs == null) return null;
  if (durationMs < 1000) return `${durationMs}ms`;
  const seconds = durationMs / 1000;
  if (seconds < 60) return `${seconds.toFixed(seconds < 10 ? 1 : 0)}s`;
  const minutes = Math.floor(seconds / 60);
  const rest = Math.round(seconds % 60);
  return `${minutes}m ${rest}s`;
}

/**
 * The provider-designated display summary of a reasoning block, or `null` when the Harness
 * supplied none. A blank value is not display text, so it is treated as absent rather than
 * rendered as an empty summary.
 */
export function reasoningSummary(data: ReasoningData): string | null {
  const text = data.displaySummary;
  if (text == null || text.trim() === "") return null;
  return text;
}

/**
 * Non-redacted reasoning text the provider emitted, or `null` when none was supplied. This is
 * deliberately separate from the provider-designated `displaySummary`.
 */
export function reasoningText(data: ReasoningData): string | null {
  const text = data.text;
  if (text == null || text.trim() === "") return null;
  return text;
}

/** Duration and token estimate of a reasoning block, in a stable display order. */
export function reasoningMeta(data: ReasoningData): string[] {
  const parts = [
    formatDuration(data.durationMs),
    data.estimatedTokens == null ? null : `~${data.estimatedTokens} tokens`,
  ];
  return parts.filter((part): part is string => part != null);
}

/** Added/deleted counts, or `null` when the evidence was not available. */
export function fileCounts(file: FileChange): string | null {
  if (file.addedLines == null && file.deletedLines == null) return null;
  const added = file.addedLines == null ? "?" : `+${file.addedLines}`;
  const deleted = file.deletedLines == null ? "?" : `−${file.deletedLines}`;
  if (file.addedLines === 0 && file.deletedLines === 0) return "0";
  return `${added} ${deleted}`;
}

export function fileActionLabel(file: FileChange): string {
  switch (file.action) {
    case "create":
      return "Created";
    case "delete":
      return "Deleted";
    case "rename":
      return "Renamed";
    case "modify":
      return "Modified";
    default:
      return "Changed";
  }
}

/** Combined command output, whichever stream(s) the Harness reported. */
export function commandOutput(data: CommandData): string | null {
  const parts: string[] = [];
  if (data.stdout != null && data.stdout !== "") parts.push(data.stdout);
  if (data.stderr != null && data.stderr !== "") parts.push(data.stderr);
  if (parts.length === 0 && data.output != null && data.output !== "") {
    return data.output;
  }
  return parts.length === 0 ? null : parts.join("\n");
}

/** Reserved tool input for a generic call, pretty-printed when it is structured JSON. */
export function structuredInput(input: unknown): string | null {
  if (input == null) return null;
  if (typeof input === "string") return input;
  try {
    return JSON.stringify(input, null, 2);
  } catch {
    return String(input);
  }
}

/** Absolute HTTP(S) destination only; anything else is refused rather than linked. */
export function safeHttpUrl(url: string | null | undefined): string | null {
  if (url == null) return null;
  try {
    const parsed = new URL(url);
    if (parsed.protocol === "http:" || parsed.protocol === "https:") {
      return parsed.toString();
    }
    return null;
  } catch {
    return null;
  }
}

const KIND_LABELS: Readonly<Record<ActivityKind, string>> = {
  lifecycle: "Lifecycle",
  message: "Message",
  reasoning: "Reasoning",
  command: "Command",
  fileRead: "Read",
  fileChange: "File change",
  toolCall: "Tool",
  backgroundTask: "Background Task",
  notification: "Notification",
  error: "Error",
  unknown: "Unknown event",
};

export function activityLabel(item: ActivityItem): string {
  if (item.kind === "toolCall" && !isOmitted(item.data)) {
    return item.data.name.trim() || KIND_LABELS.toolCall;
  }
  return KIND_LABELS[item.kind];
}

export function activityStatusLabel(item: ActivityItem): string | null {
  const status = itemStatus(item);
  return status === null ? null : ACTIVITY_STATUS_LABELS[status];
}

/** One-line, kind-aware preview used by the collapsed row and the Recent Activity feed. */
export function activityPreview(item: ActivityItem): string | null {
  if (isOmitted(item.data)) {
    return `Content omitted: ${item.data.omittedBytes} bytes`;
  }
  switch (item.kind) {
    case "lifecycle":
      return `${item.data.scope} ${item.data.phase}${
        item.data.stopReason == null ? "" : ` · ${item.data.stopReason}`
      }`;
    case "message":
      return firstLine(item.data.text);
    case "reasoning": {
      // The collapsed row and its tooltip share this preview, so it must be bounded even
      // when the retained reasoning body is one long line. The expanded body keeps the
      // complete stored text.
      const summary = preview(firstLine(reasoningSummary(item.data)));
      if (summary !== null) return summary;
      const text = preview(firstLine(reasoningText(item.data)));
      if (text !== null) return text;
      const meta = reasoningMeta(item.data);
      // Never let a metadata-only block read like supplied summary text.
      return meta.length > 0 ? `No summary supplied · ${meta.join(" · ")}` : "No summary supplied";
    }
    case "command":
      return compactCommandPreview(item.data.command);
    case "fileRead": {
      const range = lineRange(item.data.startLine, item.data.lineLimit);
      return item.data.path == null
        ? range
        : `${targetSummary(item.data.path)}${range === null ? "" : ` · ${range}`}`;
    }
    case "fileChange": {
      if (item.data.files.length === 0) return null;
      const first = item.data.files[0];
      const counts = fileCounts(first);
      const more = item.data.files.length > 1 ? ` +${item.data.files.length - 1}` : "";
      return `${targetSummary(first.path)}${counts === null ? "" : ` ${counts}`}${more}`;
    }
    case "toolCall":
      return firstLine(
        item.data.input == null ? item.data.output : structuredInput(item.data.input),
      );
    case "backgroundTask":
      return firstLine(item.data.description ?? item.data.summary ?? item.data.reportedStatus);
    case "notification":
      return firstLine(item.data.text);
    case "error":
      return firstLine(item.data.text);
    case "unknown":
      return firstLine(item.sourceType ?? null);
  }
}

/** A stable icon per kind; tool-shaped rows keep one neutral glyph. */
export function activityIcon(item: ActivityItem): LucideIcon {
  switch (item.kind) {
    case "message":
      return MessagesSquare;
    case "reasoning":
      return Brain;
    case "command":
      return SquareTerminal;
    case "fileRead":
      return FileText;
    case "fileChange":
      return FileDiff;
    case "toolCall":
      return Wrench;
    case "backgroundTask":
      return Timer;
    case "notification":
      return Bell;
    case "error":
      return AlertCircle;
    case "unknown":
      return Info;
    default:
      return Info;
  }
}

/** Case-insensitive search over every typed field the UI acts on, plus provenance. */
export function matchesSearch(item: ActivityItem, query: string): boolean {
  if (query === "") return true;
  const needle = query.toLowerCase();
  const fields: (string | null | undefined)[] = [
    item.sourceType,
    item.sourceSubtype,
    item.sourceId,
  ];
  if (!isOmitted(item.data)) {
    switch (item.kind) {
      case "lifecycle":
        fields.push(item.data.scope, item.data.phase, item.data.stopReason);
        break;
      case "message":
        fields.push(item.data.text);
        break;
      case "reasoning":
        fields.push(item.data.displaySummary, item.data.text);
        break;
      case "command":
        fields.push(item.data.command, commandOutput(item.data));
        break;
      case "fileRead":
        fields.push(item.data.path);
        break;
      case "fileChange":
        for (const file of item.data.files) {
          fields.push(file.path, file.oldPath, file.action);
        }
        break;
      case "toolCall":
        fields.push(item.data.name, item.data.output, structuredInput(item.data.input));
        break;
      case "backgroundTask":
        fields.push(
          item.data.taskId,
          item.data.description,
          item.data.reportedStatus,
          item.data.summary,
        );
        break;
      case "notification":
        fields.push(
          item.data.text,
          item.data.provider,
          item.data.identifier,
          item.data.url,
        );
        break;
      case "error":
        fields.push(item.data.text, item.data.code);
        break;
      case "unknown":
        break;
    }
  }
  return fields.some(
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
export function archiveDownloadFilename(
  task: { id: string; claimedWorkerId: string | null; run?: { executorKind: string } | null; executorKind?: string | null },
  nowMs = Date.now(),
): string {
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
