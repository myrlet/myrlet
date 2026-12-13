/**
 * Web wire contract for the #302 Task/Round model.
 *
 * The protocol team owns `fixtures/protocol/` and updates those shared JSON
 * samples; until the coordinated cutover lands there, this test checks the same
 * Web interfaces against canonical inline wire samples in
 * `roundContractFixtures.ts`. A field the Web interface requires but the sample
 * omits fails the structural assignment; the exact-key assertions catch an extra
 * key the structural check alone would allow.
 *
 * When the protocol fixtures are recut, swap the imports to those JSON files and
 * keep the assertions below.
 */

import { describe, expect, it } from "vitest";

import type {
  ActivityKind,
  CancelState,
  CoordinationState,
  ExecutorKind,
  HubEventEnvelope,
  HubEventKind,
  MetricsFreshness,
  PermissionTier,
  RoundEndReason,
  RoundSummary,
  TaskStatus,
  WorkerApprovalStatus,
  WorkerInventory,
} from "../api/types";

import {
  activityPage,
  coordinationRecord,
  hubEvents,
  roundDetail,
  roundPage,
  snapshot,
  snapshotTaskSummary,
  taskList,
  taskReads,
  taskRecord,
} from "./roundContractFixtures";

const workerInventory: WorkerInventory = {
  slots: 2,
  capabilities: ["shell", "docker"],
  executors: [
    { kind: "claude", models: ["claude-sonnet-5-5"] },
    { kind: "codex", models: [] },
  ],
};

function keysOf(value: object): string[] {
  return Object.keys(value).sort();
}

/**
 * Every Hub event kind the store can publish. The typed record fails
 * typecheck when `HubEventKind` gains or loses a member, and the sample must
 * carry exactly this set at runtime.
 */
const HUB_EVENT_KIND_COVERAGE: Record<HubEventKind, true> = {
  "task.created": true,
  "task.queued": true,
  "task.updated": true,
  "task.lifecycle": true,
  "task.finished": true,
  "task.cancelled": true,
  "task.cancel_reported": true,
  "task.progress": true,
  "task.deliverable": true,
  "task.activity": true,
  "task.archive": true,
  "task.owner_changed": true,
  "capability.changed": true,
  "space.changed": true,
  "worker.paired": true,
  "worker.rotated": true,
  "worker.revoked": true,
  "worker.approved": true,
  "worker.updated": true,
  "worker.inventory_reported": true,
  "worker.metrics_reported": true,
  "settings.security_trust": true,
  "admin.credential_revoked": true,
  "admin.web_token_changed": true,
  "inbox.changed": true,
};

/**
 * Exhaustive literal unions that cross the wire. `Record<Union, true>` fails typecheck when
 * the union gains or loses a member, so the Web contract cannot silently accept a Rust
 * enum value it does not model. Sample values are asserted against these sets below.
 */
const TASK_STATUSES: Record<TaskStatus, true> = {
  draft: true,
  held: true,
  queued: true,
  starting: true,
  running: true,
  idle: true,
  closing: true,
  finished: true,
  cancelled: true,
};

const GROUP_STATES: Record<CoordinationState, true> = { pending: true, active: true, finished: true };

const CANCEL_STATES: Record<CancelState, true> = {
  confirmed: true,
  failed: true,
  uncertain: true,
  unsupported: true,
};

const EXECUTOR_KINDS: Record<ExecutorKind, true> = {
  claude: true,
  codex: true,
  pi: true,
  process: true,
};

const WORKER_APPROVALS: Record<WorkerApprovalStatus, true> = {
  pending: true,
  approved: true,
  revoked: true,
};

const PERMISSION_TIERS: Record<PermissionTier, true> = {
  worker: true,
  owner: true,
};

const METRICS_FRESHNESS: Record<MetricsFreshness, true> = {
  fresh: true,
  stale: true,
  neverReported: true,
};

const ROUND_END_REASONS: Record<RoundEndReason, true> = {
  idle: true,
  closed: true,
  terminated: true,
  cancelled: true,
  timeout: true,
};

const ACTIVITY_KINDS: Record<ActivityKind, true> = {
  lifecycle: true,
  message: true,
  reasoning: true,
  omitted: true,
  toolCall: true,
  backgroundTask: true,
  notification: true,
  error: true,
  unknown: true,
  output: true,
};

function expectLiteral<T extends string>(
  values: Record<T, true>,
  value: string,
  label: string,
): void {
  expect(Object.keys(values), `${label} ${value}`).toContain(value);
}

describe("round contract wire shapes match the Web interfaces", () => {
  it("TaskRecord carries Round stats, the protected claim, and no Task-level progress or summary", () => {
    expect(keysOf(taskRecord)).toEqual([
      "activityCount",
      "archivedAtMs",
      "blockedBy",
      "cancelReason",
      "cancelState",
      "claimReleasedAtMs",
      "claimedAtMs",
      "claimedWorkerId",
      "controlAvailable",
      "createdAtMs",
      "deliverable",
      "depth",
      "executorKind",
      "finishedAtMs",
      "id",
      "kind",
      "lastRejectedRequestId",
      "ownerWorkerId",
      "rootTaskId",
      "rounds",
      "run",
      "slotId",
      "status",
      "subtree",
      "task",
      "terminalAtMs",
      "updatedAtMs",
      "workerOnline",
    ]);
    expect(taskRecord).not.toHaveProperty("progress");
    expect(keysOf(taskRecord.rounds)).toEqual([
      "activeMs",
      "completedSteps",
      "current",
      "knownSteps",
      "observed",
      "settled",
      "usage",
    ]);
    // Task Result is the only Deliverable content; there is no separate Summary.
    expect(keysOf(taskRecord.deliverable)).toEqual(["artifacts", "links", "result"]);
    expect(taskRecord.deliverable).not.toHaveProperty("summary");
    expect(keysOf(taskRecord.task.execution)).toEqual([
      "parameters",
      "preferredModel",
      "timeoutSeconds",
    ]);
    // RunRecord keeps no usage; usage is normalized per Round.
    expect(taskRecord.run).not.toBeNull();
    expect(keysOf(taskRecord.run!)).not.toContain("usage");
    expect(taskRecord.claimReleasedAtMs).toBeNull();
  });

  it("distinguishes a derived group from an execution and preserves paging", () => {
    expect(taskRecord.kind).toBe("execution");
    expect(coordinationRecord.kind).toBe("coordination");
    expect(coordinationRecord.task.kind).toBe(coordinationRecord.kind);
    expect(coordinationRecord.status).toBe("finished");
    expect(coordinationRecord.terminalAtMs).toBeNull();
    expect(coordinationRecord.subtree.cancelled).toBeGreaterThan(0);
    for (const task of snapshot.tasks) {
      if (task.kind === "coordination") expectLiteral(GROUP_STATES, task.status, "coordination status");
      else expectLiteral(TASK_STATUSES, task.status, "execution status");
    }
    expect(taskList.truncated).toBe(false);
    expect(keysOf(taskList)).toEqual(["nextCursor", "tasks", "totalTasks", "truncated"]);
  });

  it("sample literal values stay inside the Web wire unions", () => {
    expectLiteral(TASK_STATUSES, taskRecord.status, "TaskRecord.status");
    if (taskRecord.executorKind !== null) {
      expectLiteral(EXECUTOR_KINDS, taskRecord.executorKind, "TaskRecord.executorKind");
    }
    if (snapshotTaskSummary.cancelState !== null) {
      expectLiteral(CANCEL_STATES, snapshotTaskSummary.cancelState, "SnapshotTaskSummary.cancelState");
    }
    expectLiteral(TASK_STATUSES, snapshotTaskSummary.status, "SnapshotTaskSummary.status");
    const worker = snapshot.workers[0];
    expectLiteral(WORKER_APPROVALS, worker.approval, "SnapshotWorker.approval");
    expectLiteral(PERMISSION_TIERS, worker.permissionTier, "SnapshotWorker.permissionTier");
    expectLiteral(METRICS_FRESHNESS, worker.metrics.freshness, "WorkerMetricsSummary.freshness");
    for (const executor of worker.inventory!.executors) {
      expectLiteral(EXECUTOR_KINDS, executor.kind, "ExecutorInventory.kind");
    }
    for (const round of roundPage.rounds as readonly RoundSummary[]) {
      if (round.reason !== null) expectLiteral(ROUND_END_REASONS, round.reason, "RoundSummary.reason");
    }
    // The Activity timeline's closed kind set is part of the same wire contract.
    expect(activityPage.items.map(({ kind }): ActivityKind => kind).sort()).toEqual(Object.keys(ACTIVITY_KINDS).sort());
  });

  it("SnapshotTaskSummary exposes Round stats, connectivity and claim release without detail-only fields", () => {
    expect(keysOf(snapshotTaskSummary)).toEqual([
      "activityCount",
      "archivedAtMs",
      "blockedBy",
      "cancelState",
      "claimReleasedAtMs",
      "claimedWorkerId",
      "controlAvailable",
      "createdAtMs",
      "dependencies",
      "depth",
      "executorKind",
      "finishedAtMs",
      "id",
      "kind",
      "parentTaskId",
      "rootTaskId",
      "rounds",
      "slotId",
      "sourceTaskId",
      "spaceId",
      "status",
      "subtree",
      "title",
      "updatedAtMs",
      "workerOnline",
    ]);
    expect(snapshotTaskSummary).not.toHaveProperty("terminalAtMs");
    // Progress is derived per Round; there is no Task-level progress summary.
    expect(snapshotTaskSummary).not.toHaveProperty("progressSummary");
    expect(typeof snapshotTaskSummary.workerOnline).toBe("boolean");
    expect(typeof snapshotTaskSummary.controlAvailable).toBe("boolean");
  });

  it("GlobalSnapshot carries the worker and bounded Task read models", () => {
    expect(keysOf(snapshot)).toEqual([
      "generatedAtMs",
      "schemaVersion",
      "tasks",
      "tasksTruncated",
      "totalTasks",
      "workers",
    ]);
    expect(keysOf(snapshot.workers[0])).toEqual([
      "activeTasks",
      "approval",
      "inventory",
      "lastSeenAtMs",
      "metrics",
      "name",
      "online",
      "permissionTier",
      "revoked",
      "roles",
      "unknownCapabilities",
      "workerId",
    ]);
    expect(keysOf(snapshot.tasks[0])).toEqual(keysOf(snapshotTaskSummary));
  });

  it("TaskReadResponse models the Rust untagged full/related union without executionState", () => {
    const [full, related] = taskReads;
    expect(keysOf(full)).toEqual(["related", "relatedTruncated", "task"]);
    expect(keysOf(related)).toEqual(["summary"]);
    if (!("task" in full)) {
      throw new Error("the full Task read sample lost its task");
    }
    expect(keysOf(full.task)).toEqual(keysOf(taskRecord));
    expect(full).not.toHaveProperty("executionState");
  });

  it("RoundPage and RoundDetail keep the ascending summary and optional plan/result", () => {
    expect(keysOf(roundPage)).toEqual(["nextAfter", "rounds"]);
    expect(keysOf(roundPage.rounds[0])).toEqual([
      "completedSteps",
      "endedAtMs",
      "hasResult",
      "knownSteps",
      "number",
      "reason",
      "requestId",
      "startedAtMs",
      "taskId",
      "usage",
    ]);
    expect(keysOf(roundDetail)).toEqual(
      keysOf(roundPage.rounds[0]).concat(["progress", "result"]).sort(),
    );
    expect(roundPage.rounds.map((round: RoundSummary) => round.number)).toEqual([1, 2]);
  });

  it("WorkerInventory keeps its camelCase keys", () => {
    expect(keysOf(workerInventory)).toEqual([
      "capabilities",
      "executors",
      "slots",
    ]);
    expect(keysOf(workerInventory.executors[0])).toEqual(["kind", "models"]);
  });

  it("hub-event sample covers every HubEventKind exactly once", () => {
    const events: readonly HubEventEnvelope[] = hubEvents;
    expect(events).toHaveLength(Object.keys(HUB_EVENT_KIND_COVERAGE).length);
    expect(events.map((event) => event.kind).sort()).toEqual(
      Object.keys(HUB_EVENT_KIND_COVERAGE).sort(),
    );
    for (const event of events) {
      expect(keysOf(event)).toEqual(["createdAtMs", "kind", "payload"]);
    }
    const kinds = new Set(events.map((event) => event.kind));
    expect(kinds.has("task.lifecycle")).toBe(true);
    expect(kinds.has("task.archive")).toBe(true);
  });
});
