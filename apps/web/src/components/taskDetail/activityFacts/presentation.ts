/**
 * Activity row labels, one-line previews and case-insensitive search over the
 * typed fields each kind renders.
 */

import type { ActivityItem, ActivityKind } from "../../../api/types";
import { ACTIVITY_STATUS_LABELS } from "../../../format";
import { backgroundFailureStatus, itemStatus } from "./classification";
import { reasoningMeta, reasoningSummary, reasoningText } from "./reasoning";
import { compactInput, firstLine, preview, structuredInput } from "./text";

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
