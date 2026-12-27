// @vitest-environment node

/**
 * SSE invalidation scopes: a hint never widens into the wrong read, and a
 * merged hint keeps every flag its parts required.
 */

import { describe, expect, it } from "vitest";

import { mergeIntent, NO_REFRESH, refreshIntentFor, SNAPSHOT_ONLY } from "./refreshIntent";

describe("refreshIntentFor", () => {
  it("maps detail-only hints to a selected record read", () => {
    for (const kind of ["task.archive", "task.deliverable"] as const) {
      expect(refreshIntentFor(kind)).toEqual({
        selected: "detail",
        settings: false,
        snapshot: false,
      });
    }
  });

  it("keeps the Snapshot read for derived Round stats and Activity counts", () => {
    // Snapshot summaries carry derived Round stats and activityCount, so Board
    // and List rows would stay stale without a Snapshot read.
    for (const kind of ["task.progress", "task.activity", "task.lifecycle"] as const) {
      expect(refreshIntentFor(kind)).toEqual({
        selected: "detail",
        settings: false,
        snapshot: true,
      });
    }
  });

  it("refreshes only the policy for a settings change", () => {
    expect(refreshIntentFor("settings.security_trust")).toEqual({
      selected: "none",
      settings: true,
      snapshot: false,
    });
  });

  it("reads the Snapshot and full selection for lifecycle hints", () => {
    for (const kind of [
      "task.created",
      "task.queued",
      "task.finished",
      "task.failed",
      "task.cancelled",
      "task.cancel_reported",
      "task.updated",
      "task.owner_changed",
    ] as const) {
      expect(refreshIntentFor(kind)).toEqual({
        selected: "full",
        settings: false,
        snapshot: true,
      });
    }
  });

  it("keeps a Snapshot read for Worker, capability, and Space news", () => {
    for (const kind of [
      "capability.changed",
      "space.changed",
      "worker.paired",
      "worker.rotated",
      "worker.revoked",
      "worker.approved",
      "worker.updated",
      "worker.inventory_reported",
      "worker.presence",
      "worker.pending_approval",
      "worker.offline",
    ] as const) {
      expect(refreshIntentFor(kind)).toEqual(SNAPSHOT_ONLY);
    }
  });

  it("reads the Snapshot for standalone Schedule changes", () => {
    expect(refreshIntentFor("schedule.changed")).toEqual(SNAPSHOT_ONLY);
  });

  it("leaves inbox/chat alert revisions and resync handling to their own paths", () => {
    for (const kind of ["inbox.attention_required", "chat.owner_mentioned", "resyncRequired"] as const) {
      expect(refreshIntentFor(kind)).toEqual(NO_REFRESH);
    }
  });

  it("rechecks the browser session only on Web credential changes", () => {
    expect(refreshIntentFor("admin.credential_issued")).toEqual(NO_REFRESH);
    expect(refreshIntentFor("admin.credential_revoked")).toEqual(NO_REFRESH);
    expect(refreshIntentFor("admin.web_token_changed")).toEqual(SNAPSHOT_ONLY);
  });
});

describe("mergeIntent", () => {
  it("keeps a Snapshot read when a detail hint merges with Worker news", () => {
    expect(
      mergeIntent(refreshIntentFor("task.activity"), refreshIntentFor("worker.approved")),
    ).toEqual({ selected: "detail", settings: false, snapshot: true });
  });

  it("keeps a Snapshot read when a settings hint merges with Worker news", () => {
    expect(
      mergeIntent(
        refreshIntentFor("settings.security_trust"),
        refreshIntentFor("worker.approved"),
      ),
    ).toEqual({ selected: "none", settings: true, snapshot: true });
  });

  it("widens rather than narrows", () => {
    expect(
      mergeIntent(refreshIntentFor("task.activity"), refreshIntentFor("task.finished")),
    ).toEqual({ selected: "full", settings: false, snapshot: true });
    expect(
      mergeIntent(refreshIntentFor("task.finished"), refreshIntentFor("task.activity")),
    ).toEqual({ selected: "full", settings: false, snapshot: true });
  });

  it("keeps a neutral hint from inventing a read when merged with a Task hint", () => {
    const neutral = refreshIntentFor("admin.credential_revoked");
    const task = refreshIntentFor("task.finished");
    expect(mergeIntent(neutral, task)).toEqual({ selected: "full", settings: false, snapshot: true });
    expect(mergeIntent(task, neutral)).toEqual({ selected: "full", settings: false, snapshot: true });
  });

  it("never invents a read from two neutral hints", () => {
    expect(mergeIntent(NO_REFRESH, NO_REFRESH)).toEqual(NO_REFRESH);
  });
});
