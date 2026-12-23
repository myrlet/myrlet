/**
 * Pure mapping from the shared SSE notification events to lightweight Web UI
 * alerts. Notification payloads carry minimal pointer metadata only; this
 * module extracts those pointers for a Toast and navigation target and never
 * turns a notification body into authoritative view state.
 */

import type { HubEventKind, HubStreamEvent } from "../api/types";
import { shortId } from "./shortId";

type HubNotificationKind =
  | "inbox.attention_required"
  | "chat.owner_mentioned"
  | "task.failed"
  | "task.finished"
  | "worker.pending_approval"
  | "worker.offline";

type HubNotificationTarget =
  | { kind: "task"; taskId: string }
  | { kind: "inbox"; taskId: string; messageId: string }
  | { kind: "chat"; spaceId: string; messageId: string }
  | { kind: "workers"; workerId: string };

export interface HubNotificationAlert {
  /** Stable stream position; repeated delivery of one occurrence is ignored by the view. */
  readonly id: string;
  readonly kind: HubNotificationKind;
  readonly message: string;
  readonly tone: "neutral" | "error";
  readonly target: HubNotificationTarget;
}

const NOTIFICATION_KINDS: ReadonlySet<HubEventKind> = new Set<HubEventKind>([
  "inbox.attention_required",
  "chat.owner_mentioned",
  "task.failed",
  "task.finished",
  "worker.pending_approval",
  "worker.offline",
]);

function objectOf(value: unknown): Record<string, unknown> | null {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function stringOf(record: Record<string, unknown>, key: string): string | null {
  const value = record[key];
  return typeof value === "string" && value !== "" ? value : null;
}

/** Map one positioned SSE event to an alert, or `null` for non-notifications. */
export function notificationAlertFromEvent(event: HubStreamEvent): HubNotificationAlert | null {
  if (!NOTIFICATION_KINDS.has(event.kind)) {
    return null;
  }
  const kind = event.kind as HubNotificationKind;
  const payload = objectOf(event.payload);
  const data = payload ? objectOf(payload.data) : null;
  if (!data) {
    return null;
  }
  const id = `${event.epochId}:${event.eventSeq}:${kind}`;
  switch (kind) {
    case "inbox.attention_required": {
      const messageId = stringOf(data, "message_id");
      const spaceId = stringOf(data, "space_id");
      const taskId = stringOf(data, "task_id");
      const attentionKind = data.attention_kind === "decision_request"
        ? "decision_request"
        : data.attention_kind === "unread_message" ? "unread_message" : null;
      if (!messageId || !spaceId || !taskId || !attentionKind) return null;
      return {
        id,
        kind,
        message: attentionKind === "decision_request"
          ? `Decision requested · ${shortId(taskId)}`
          : `New Inbox message · ${shortId(taskId)}`,
        tone: "neutral",
        target: { kind: "inbox", taskId, messageId },
      };
    }
    case "chat.owner_mentioned": {
      const messageId = stringOf(data, "message_id");
      const spaceId = stringOf(data, "space_id");
      if (!messageId || !spaceId) return null;
      return {
        id,
        kind,
        message: `Owner mentioned · ${spaceId}`,
        tone: "neutral",
        target: { kind: "chat", spaceId, messageId },
      };
    }
    case "task.failed":
    case "task.finished": {
      const taskId = stringOf(data, "task_id");
      const spaceId = stringOf(data, "space_id");
      if (!taskId || !spaceId) return null;
      return {
        id,
        kind,
        message: `${kind === "task.failed" ? "Task failed" : "Task finished"} · ${shortId(taskId)}`,
        tone: kind === "task.failed" ? "error" : "neutral",
        target: { kind: "task", taskId },
      };
    }
    case "worker.pending_approval":
    case "worker.offline": {
      const workerId = stringOf(data, "worker_id");
      if (!workerId) return null;
      return {
        id,
        kind,
        message: `${kind === "worker.offline" ? "Worker offline" : "Worker pending approval"} · ${shortId(workerId)}`,
        tone: kind === "worker.offline" ? "error" : "neutral",
        target: { kind: "workers", workerId },
      };
    }
  }
}
