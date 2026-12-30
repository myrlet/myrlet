// @vitest-environment node

/**
 * SSE invalidation scopes: a hint never widens into the wrong read, and a
 * merged hint keeps every flag its parts required.
 */

import { describe, expect, it } from "vitest";

import {
  BACKGROUND_ACTIVITY_REFRESH_MS,
  isBackgroundActivityHint,
  mergeIntent,
  nextRefreshDeadlineMs,
  NO_REFRESH,
  REFRESH_DEBOUNCE_MS,
  refreshIntentFor,
  SNAPSHOT_ONLY,
} from "./refreshIntent";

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

describe("background Activity coalescing", () => {
  it("treats only another Task's Activity as background telemetry", () => {
    const other = refreshIntentFor("task.activity", { taskId: "task-2", selectedTaskId: "task-1" });
    const selected = refreshIntentFor("task.activity", { taskId: "task-1", selectedTaskId: "task-1" });
    const unknown = refreshIntentFor("task.activity", { selectedTaskId: "task-1" });
    const lifecycle = refreshIntentFor("task.lifecycle", { taskId: "task-2", selectedTaskId: "task-1" });

    expect(isBackgroundActivityHint("task.activity", other)).toBe(true);
    expect(isBackgroundActivityHint("task.activity", selected)).toBe(false);
    expect(isBackgroundActivityHint("task.activity", unknown)).toBe(false);
    expect(isBackgroundActivityHint("task.lifecycle", lifecycle)).toBe(false);
  });

  it("keeps the first background refresh prompt and spaces later ones by the interval", () => {
    expect(
      nextRefreshDeadlineMs({
        nowMs: 0,
        armedDeadlineMs: null,
        backgroundOnly: true,
        lastBackgroundRefreshAtMs: null,
      }),
    ).toBe(REFRESH_DEBOUNCE_MS);

    expect(
      nextRefreshDeadlineMs({
        nowMs: 100,
        armedDeadlineMs: null,
        backgroundOnly: true,
        lastBackgroundRefreshAtMs: 0,
      }),
    ).toBe(BACKGROUND_ACTIVITY_REFRESH_MS);

    // Once the interval has passed, the ordinary debounce is the floor.
    expect(
      nextRefreshDeadlineMs({
        nowMs: 5_000,
        armedDeadlineMs: null,
        backgroundOnly: true,
        lastBackgroundRefreshAtMs: 0,
      }),
    ).toBe(5_000 + REFRESH_DEBOUNCE_MS);
  });

  it("never extends an armed deadline and pulls a background deadline forward for immediate hints", () => {
    // A later background hint keeps the already-armed timer.
    expect(
      nextRefreshDeadlineMs({
        nowMs: 200,
        armedDeadlineMs: 1_000,
        backgroundOnly: true,
        lastBackgroundRefreshAtMs: 0,
      }),
    ).toBe(1_000);

    // An immediate hint pulls the throttled timer forward to the ordinary debounce.
    expect(
      nextRefreshDeadlineMs({
        nowMs: 200,
        armedDeadlineMs: 1_000,
        backgroundOnly: false,
        lastBackgroundRefreshAtMs: 0,
      }),
    ).toBe(200 + REFRESH_DEBOUNCE_MS);

    // A later immediate hint inside an already-prompt debounce does not move it.
    expect(
      nextRefreshDeadlineMs({
        nowMs: 100,
        armedDeadlineMs: 150,
        backgroundOnly: false,
        lastBackgroundRefreshAtMs: null,
      }),
    ).toBe(150);
  });

  it("settles a sustained background burst at one Snapshot refresh per interval", () => {
    let armed: number | null = null;
    let lastBackgroundRefreshAtMs: number | null = null;
    const firedAt: number[] = [];
    const hintAt = (nowMs: number) => {
      if (armed !== null && armed <= nowMs) {
        firedAt.push(armed);
        lastBackgroundRefreshAtMs = armed;
        armed = null;
      }
      armed = nextRefreshDeadlineMs({
        nowMs,
        armedDeadlineMs: armed,
        backgroundOnly: true,
        lastBackgroundRefreshAtMs,
      });
    };

    for (let nowMs = 0; nowMs <= 4_000; nowMs += 100) hintAt(nowMs);

    expect(firedAt).toEqual([150, 1_150, 2_150, 3_150]);
    expect(armed).toBe(4_150);
  });
});
