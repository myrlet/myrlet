/**
 * Activity classification: lifecycle status, explicit error reports, tool
 * categories and the filter buckets. Pure predicates over normalized items.
 */

import type { ActivityItem, ActivityStatus, ToolCallData } from "../../../api/types";
import type { ActivityFilter } from "../../../model/activityFilters";

export const ACTIVITY_FILTERS: readonly { id: ActivityFilter; label: string }[] = [
  { id: "key", label: "Key Milestones" },
  { id: "tools", label: "Tools" },
  { id: "errors", label: "Errors" },
  { id: "edits", label: "Edits" },
  { id: "all", label: "All" },
];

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

/**
 * A legacy empty or whitespace-only message row is a historical placeholder, not displayable
 * Activity. The stored item and its original `seq` stay untouched; the timeline just never
 * renders it as a blank Message row.
 */
export function isMessagePlaceholder(item: ActivityItem): boolean {
  return item.kind === "message" && item.data.text.trim() === "";
}
