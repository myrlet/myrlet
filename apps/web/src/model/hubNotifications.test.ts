// @vitest-environment node

import { describe, expect, it } from "vitest";

import type { HubEventKind, HubStreamEvent } from "../api/types";
import { notificationAlertFromEvent } from "./hubNotifications";

let seq = 0;

function event(kind: HubEventKind, data: unknown): HubStreamEvent {
  seq += 1;
  return {
    kind,
    createdAtMs: seq,
    eventSeq: seq,
    epochId: "epoch-1",
    payload: {
      eventId: `evt_${seq}`,
      name: kind,
      timestamp: "2026-12-23T00:00:00Z",
      data,
      cursor: null,
    },
  };
}

describe("notificationAlertFromEvent", () => {
  it("maps inbox attention to an actionable Inbox alert", () => {
    const alert = notificationAlertFromEvent(event("inbox.attention_required", {
      message_id: "msg-1",
      space_id: "general",
      task_id: "ABCDEFGHJKMNPQRS",
      attention_kind: "decision_request",
    }));
    expect(alert).toMatchObject({
      kind: "inbox.attention_required",
      tone: "neutral",
      message: "Decision requested · ABCDEFGHJKMN",
      target: {
        kind: "inbox",
        messageId: "msg-1",
        taskId: "ABCDEFGHJKMNPQRS",
      },
    });
  });

  it("maps owner mentions to a Space Chat alert", () => {
    const alert = notificationAlertFromEvent(event("chat.owner_mentioned", {
      message_id: "msg-2",
      space_id: "ops",
      task_id: null,
      mentions: ["owner"],
    }));
    expect(alert?.target).toEqual({
      kind: "chat",
      spaceId: "ops",
      messageId: "msg-2",
    });
  });

  it("maps task.failed and task.finished to Task alerts without treating payload as state", () => {
    const failed = notificationAlertFromEvent(event("task.failed", {
      space_id: "general",
      task_id: "ABCDEFGHJKMNPQRS",
      failed_at: "2026-12-23T00:00:00Z",
      failure_category: "terminated",
    }));
    expect(failed).toMatchObject({
      kind: "task.failed",
      tone: "error",
      target: { kind: "task", taskId: "ABCDEFGHJKMNPQRS" },
    });
    const finished = notificationAlertFromEvent(event("task.finished", {
      space_id: "general",
      task_id: "ABCDEFGHJKMNPQRS",
      finished_at: "2026-12-23T00:00:00Z",
    }));
    expect(finished).toMatchObject({
      kind: "task.finished",
      tone: "neutral",
      target: { kind: "task", taskId: "ABCDEFGHJKMNPQRS" },
    });
  });

  it("maps worker approval and offline alerts to the Workers panel", () => {
    const pending = notificationAlertFromEvent(event("worker.pending_approval", {
      worker_id: "0123456789ABCDEF",
    }));
    expect(pending?.target).toEqual({ kind: "workers", workerId: "0123456789ABCDEF" });
    const offline = notificationAlertFromEvent(event("worker.offline", {
      worker_id: "0123456789ABCDEF",
      offline_at: "2026-12-23T00:00:00Z",
    }));
    expect(offline).toMatchObject({
      kind: "worker.offline",
      tone: "error",
      target: { kind: "workers", workerId: "0123456789ABCDEF" },
    });
  });

  it("ignores store invalidations, resyncRequired, and malformed notification payloads", () => {
    expect(notificationAlertFromEvent(event("task.finished", undefined))).toBeNull();
    expect(notificationAlertFromEvent({
      kind: "task.finished",
      createdAtMs: 1,
      eventSeq: 1,
      epochId: "epoch-1",
      payload: { taskId: "ABCDEFGHJKMNPQRS", status: "finished" },
    })).toBeNull();
    expect(notificationAlertFromEvent({
      kind: "resyncRequired",
      createdAtMs: 1,
      eventSeq: 1,
      epochId: "epoch-1",
      payload: { resyncRequired: true },
    })).toBeNull();
    expect(notificationAlertFromEvent(event("task.failed", { task_id: "ABCDEFGHJKMNPQRS" }))).toBeNull();
  });
});
