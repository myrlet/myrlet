// @vitest-environment node

/**
 * Activity invalidation routing: only `task.activity` names a Task, and its
 * payload is read for `taskId` only. Every other event kind and every malformed
 * payload is unrelated news.
 */

import { describe, expect, it } from "vitest";

import type { HubEventEnvelope } from "../api/types";
import { activityTaskId, eventTaskId } from "./activityEvents";

function envelope(kind: HubEventEnvelope["kind"], payload: unknown): HubEventEnvelope {
  return { kind, createdAtMs: 1, payload };
}

describe("activityTaskId", () => {
  it("reads the Task named by a task.activity frame", () => {
    expect(activityTaskId(envelope("task.activity", { taskId: "t1" }))).toBe("t1");
  });

  it("ignores unrelated event kinds even when they carry a taskId", () => {
    expect(activityTaskId(envelope("task.deliverable", { taskId: "t1" }))).toBeNull();
    expect(activityTaskId(envelope("task.progress", { taskId: "t1" }))).toBeNull();
    expect(activityTaskId(envelope("task.updated", { taskId: "t1" }))).toBeNull();
  });

  it("ignores a missing, empty, or non-string payload taskId", () => {
    expect(activityTaskId(envelope("task.activity", null))).toBeNull();
    expect(activityTaskId(envelope("task.activity", {}))).toBeNull();
    expect(activityTaskId(envelope("task.activity", { taskId: "" }))).toBeNull();
    expect(activityTaskId(envelope("task.activity", { taskId: 7 }))).toBeNull();
  });
});

describe("eventTaskId", () => {
  it("reads the pointer from unified notification data", () => {
    expect(eventTaskId(envelope("task.failed", {
      data: { task_id: "ABCDEFGHJKMNPQRS" },
    }))).toBe("ABCDEFGHJKMNPQRS");
    expect(eventTaskId(envelope("task.failed", { data: { task_id: "" } }))).toBeNull();
  });
});
