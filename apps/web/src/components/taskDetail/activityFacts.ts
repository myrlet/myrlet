/**
 * Shared Activity facts: filtering buckets, labels, previews, and the small typed
 * accessors that keep each kind's renderer honest about what the Harness actually reported.
 *
 * Pure helpers only. Activity is never a verdict: a missing field stays unknown, an `isError`
 * report stays on its call, and nothing is inferred from the Task's final status.
 */

import { formatDurationMs } from "../../format";
import type {
  ActivityItem,
  ActivityKind,
  ActivityStatus,
  ReasoningData,
  ToolCallData,
} from "../../api/types";
import type { ActivityFilter } from "../../model/activityFilters";
import { ACTIVITY_STATUS_LABELS } from "../../format";

export const ACTIVITY_FILTERS: readonly { id: ActivityFilter; label: string }[] = [
  { id: "key", label: "Key Milestones" },
  { id: "tools", label: "Tools" },
  { id: "errors", label: "Errors" },
  { id: "edits", label: "Edits" },
  { id: "all", label: "All" },
];

const LOG_KINDS: Record<ActivityKind, string> = {
  lifecycle: "sys", message: "msg", error: "err", notification: "note", backgroundTask: "job",
  reasoning: "think", toolCall: "tool", unknown: "other", output: "out", omitted: "omit",
};

export function logKind(item: ActivityItem) {
  return reportedError(item) ? "err" : LOG_KINDS[item.kind];
}

/** The lifecycle status of an item, if its kind carries one. */
export function itemStatus(item: ActivityItem): ActivityStatus | null {
  switch (item.kind) {
    case "message":
    case "reasoning":
    case "toolCall":
    case "backgroundTask":
      return item.data.status;
    default:
      return null;
  }
}

/** Whether a tool call explicitly reported an error. */
export function isToolError(item: ActivityItem): boolean {
  return item.kind === "toolCall" && item.data.isError === true;
}

/** Native background statuses that explicitly report failure, not an unknown ending. */
const BACKGROUND_FAILURE_STATUSES = new Set([
  "failed",
  "failure",
  "error",
  "killed",
  "cancelled",
  "canceled",
  "aborted",
  "stopped",
  "timeout",
  "timed_out",
  "timedout",
  "interrupted",
  "dead",
]);

/** The explicit native failure status of a background task, or `null` when none was reported. */
export function backgroundFailureStatus(item: ActivityItem): string | null {
  if (item.kind !== "backgroundTask") return null;
  const reported = item.data.reportedStatus;
  if (reported == null) return null;
  const trimmed = reported.trim();
  if (trimmed === "") return null;
  return BACKGROUND_FAILURE_STATUSES.has(trimmed.toLowerCase()) ? trimmed : null;
}

/** Whether a background task explicitly reported failure. Terminal success and unknown stay distinct. */
export function isBackgroundTaskError(item: ActivityItem): boolean {
  return backgroundFailureStatus(item) !== null;
}

/** A Harness-level error, a tool call that reported an error, or an explicitly failed background job. */
export function reportedError(item: ActivityItem): boolean {
  return item.kind === "error" || isToolError(item) || isBackgroundTaskError(item);
}

/** Prefer the Hub category. Older records may carry just a native name. */
export function toolCategory(data: ToolCallData) {
  if (data.category != null) return data.category;
  const name = data.name.trim().toLowerCase();
  if (name === "bash") return "shell";
  if (name === "read") return "read";
  if (/^(?:multi[_-]?)?(?:edit|write|apply[_-]?patch|replace)(?:[_-]?file)?$/.test(name)) return "edit";
  return null;
}

export function matchesFilter(item: ActivityItem, filter: ActivityFilter): boolean {
  switch (filter) {
    case "all":
      return true;
    case "errors":
      return reportedError(item);
    case "key": {
      if (reportedError(item) || item.kind === "message" || item.kind === "output" || item.kind === "notification") return true;
      if (item.kind === "backgroundTask") return item.data.status !== "completed";
      if (item.kind !== "toolCall") return false;
      const category = toolCategory(item.data);
      return item.data.status !== "completed" || category === "shell" || category === "read" || category === "edit" || category === "write";
    }
    case "tools":
      return item.kind === "toolCall";
    case "edits": {
      if (item.kind !== "toolCall") return false;
      const category = toolCategory(item.data);
      return category === "edit" || category === "write";
    }
  }
}

/** Longest inline message preview. */
const PREVIEW_CHARS = 400;

/** First non-empty line of text; CSS handles visual overflow naturally. */
function firstLine(text: string | null | undefined): string | null {
  if (text == null) return null;
  const line = text
    .split(/\r?\n/)
    .map((part) => part.trim())
    .find((part) => part !== "");
  return line ?? null;
}

function preview(text: string | null | undefined): string | null {
  if (text == null || text === "") return null;
  return text.length > PREVIEW_CHARS ? `${text.slice(0, PREVIEW_CHARS)}…` : text;
}

/**
 * A legacy empty or whitespace-only message row is a historical placeholder, not displayable
 * Activity. The stored item and its original `seq` stay untouched; the timeline just never
 * renders it as a blank Message row.
 */
export function isMessagePlaceholder(item: ActivityItem): boolean {
  return item.kind === "message" && item.data.text.trim() === "";
}

export type ActivityTimeSource = "source" | "receipt";

/** One valid Activity display time and which observation supplied it. */
export interface ActivityDisplayTime {
  readonly ms: number;
  readonly source: ActivityTimeSource;
}

/** A valid Unix-millisecond instant for display; malformed values stay unknown. */
export function validActivityTimeMs(ms: number | null | undefined): ms is number {
  return typeof ms === "number" && Number.isSafeInteger(ms) && ms >= 0 && Number.isFinite(new Date(ms).getTime());
}

/** Prefer reliable native source time, then first Hub receipt time; otherwise unknown. */
export function activityDisplayTime(
  item: Pick<ActivityItem, "timestampMs" | "receivedAtMs">,
): ActivityDisplayTime | null {
  if (validActivityTimeMs(item.timestampMs)) return { ms: item.timestampMs, source: "source" };
  if (validActivityTimeMs(item.receivedAtMs)) return { ms: item.receivedAtMs, source: "receipt" };
  return null;
}

export function activityTimeSourceLabel(source: ActivityTimeSource | null): string {
  if (source === "source") return "Source time";
  if (source === "receipt") return "Hub receipt time";
  return "Sequence order";
}

export { formatDurationMs as formatDuration } from "../../format";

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

/** A reasoning block with neither provider display summary nor emitted non-redacted text. */
export function isMetadataOnlyReasoning(item: ActivityItem): boolean {
  return (
    item.kind === "reasoning" &&
    reasoningSummary(item.data) === null &&
    reasoningText(item.data) === null
  );
}

/** Duration and token estimate of a reasoning block, in a stable display order. */
export function reasoningMeta(
  data: ReasoningData,
  options?: { omitDuration?: boolean },
): string[] {
  const parts = [
    options?.omitDuration ? null : formatDurationMs(data.durationMs),
    data.estimatedTokens == null ? null : `~${data.estimatedTokens} tokens`,
  ];
  return parts.filter((part): part is string => part != null);
}

/** Total metadata of a compact reasoning group only when every member reported that value. */
export function reasoningGroupMeta(items: readonly ActivityItem[]): string[] {
  const reasoning = items.filter(
    (item): item is Extract<ActivityItem, { kind: "reasoning" }> => item.kind === "reasoning",
  );
  if (reasoning.length === 0 || reasoning.length !== items.length) return [];
  const durations = reasoning.map((item) => item.data.durationMs);
  const tokens = reasoning.map((item) => item.data.estimatedTokens);
  const completeDurations = durations.every(
    (value): value is number => typeof value === "number" && Number.isFinite(value) && value >= 0,
  );
  const completeTokens = tokens.every(
    (value): value is number => typeof value === "number" && Number.isFinite(value) && value >= 0,
  );
  const parts: string[] = [];
  if (completeDurations) {
    const total = durations.reduce((sum, value) => sum + value, 0);
    parts.push(formatDurationMs(total) ?? "");
  }
  if (completeTokens) {
    const total = tokens.reduce((sum, value) => sum + value, 0);
    parts.push(`~${total} tokens`);
  }
  return parts.filter((part) => part !== "");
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
function commandPreview(value: string) {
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
function compactInput(input: unknown): string | null {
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

const KIND_LABELS: Readonly<Record<ActivityKind, string>> = {
  lifecycle: "Lifecycle",
  message: "Message",
  reasoning: "Reasoning",
  toolCall: "Tool",
  backgroundTask: "Background Task",
  notification: "Notification",
  error: "Error",
  unknown: "Unknown event",
  output: "Output",
  omitted: "Omitted content",
};

export function activityLabel(item: ActivityItem): string {
  if (item.kind === "toolCall") {
    return item.data.name.trim() || KIND_LABELS.toolCall;
  }
  if (item.kind === "unknown" && item.sourceType?.trim().toLowerCase() === "system") {
    return "Unknown system event";
  }
  return KIND_LABELS[item.kind];
}

export function activityStatusLabel(item: ActivityItem): string | null {
  const status = itemStatus(item);
  return status === null ? null : ACTIVITY_STATUS_LABELS[status];
}

/** One-line preview shared by log rows and the density scrubber. */
export function activityPreview(
  item: ActivityItem,
  options?: { omitDuration?: boolean },
): string | null {
  switch (item.kind) {
    case "omitted":
      return `Content omitted: ${item.data.omittedBytes} bytes`;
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
      const meta = reasoningMeta(item.data, options);
      // Never let a metadata-only block read like supplied summary text.
      return meta.length > 0 ? `No summary supplied · ${meta.join(" · ")}` : "No summary supplied";
    }
    case "toolCall":
      return item.data.input == null ? firstLine(item.data.output) : compactInput(item.data.input);
    case "backgroundTask": {
      const failure = backgroundFailureStatus(item);
      const detail = firstLine(item.data.description ?? item.data.summary);
      if (failure !== null) {
        return detail == null ? `Reported ${failure}` : `${detail} · ${failure}`;
      }
      return detail ?? firstLine(item.data.reportedStatus);
    }
    case "notification":
      return firstLine(item.data.text);
    case "error":
      return firstLine(item.data.text);
    case "output":
      return firstLine(item.data.text);
    case "unknown": {
      const sourceType = firstLine(item.sourceType ?? null);
      const sourceSubtype = firstLine(item.sourceSubtype ?? null);
      if (sourceType !== null && sourceSubtype !== null) return `${sourceType} · ${sourceSubtype}`;
      return sourceSubtype ?? sourceType;
    }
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
  switch (item.kind) {
    case "lifecycle":
      fields.push(item.data.scope, item.data.phase, item.data.stopReason);
      break;
    case "message":
      fields.push(item.data.text);
      break;
    case "reasoning":
      fields.push(item.data.displaySummary, item.data.text, ...reasoningMeta(item.data));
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
    case "output":
      fields.push(item.data.text);
      break;
    case "unknown":
    case "omitted":
      break;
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
