/**
 * Rust <-> Web wire contract fixtures.
 *
 * The JSON checked in under `fixtures/protocol/` is the shared contract sample:
 * this test proves the Web interfaces accept the Rust wire shape, and
 * `crates/protocol/tests/web_contract.rs` proves each Rust DTO deserializes and
 * re-serializes the same bytes unchanged. Renaming a field on either side, or
 * dropping a required field from a Web interface, breaks one of the two tests.
 *
 * `resolveJsonModule` widens JSON strings to `string`, so a raw import cannot be
 * assigned to an interface whose fields are literal unions (`status`, `kind`,
 * ...). `WireShape` keeps every key, optional modifier, nested object, and
 * array element of the target interface while widening only the leaves; a
 * missing or newly required field is therefore a typecheck failure. Exact
 * key-set assertions below catch an extra key the structural assignment cannot.
 */

import { describe, expect, it } from "vitest";

import type {
  ActivityKind,
  TaskActivityResponse,
  CancelState,
  ExecutorKind,
  GlobalSnapshot,
  HubEventEnvelope,
  HubEventKind,
  MetricsFreshness,
  MetricScope,
  PermissionTier,
  SnapshotTaskSummary,
  TaskReadResponse,
  TaskRecord,
  TaskListResponse,
  CoordinationState,
  TaskStatus,
  WorkerApprovalStatus,
  WorkerInventory,
} from "../api/types";

import activityFixture from "./fixtures/protocol/activity-page.json";
import hubEventFixtures from "./fixtures/protocol/hub-event.json";
import snapshotFixture from "./fixtures/protocol/snapshot.json";
import snapshotTaskSummaryFixture from "./fixtures/protocol/snapshot-task-summary.json";
import taskReadFixtures from "./fixtures/protocol/task-read.json";
import taskListFixture from "./fixtures/protocol/task-list.json";
import coordinationFixture from "./fixtures/protocol/task-record-coordination.json";
import taskRecordFixture from "./fixtures/protocol/task-record.json";
import workerInventoryFixture from "./fixtures/protocol/worker-inventory.json";

/** The target interface with every leaf widened for a JSON import. */
type WireShape<T> = T extends string
  ? string
  : T extends number
    ? number
    : T extends boolean
      ? boolean
      : T extends readonly (infer Item)[]
        ? WireShape<Item>[]
        : T extends object
          ? { [Key in keyof T]: WireShape<T[Key]> }
          : T;

// Compile-time assignments: a required Web field missing from the fixture, or a
// fixture whose nesting no longer matches the interface, fails `tsc`.
const activityPage: WireShape<TaskActivityResponse> = activityFixture;
const group: WireShape<TaskRecord> = coordinationFixture;
const page: WireShape<TaskListResponse> = taskListFixture;
const taskRecord: WireShape<TaskRecord> = taskRecordFixture;
const snapshotTaskSummary: WireShape<SnapshotTaskSummary> = snapshotTaskSummaryFixture;
const snapshot: WireShape<GlobalSnapshot> = snapshotFixture;
const hubEvents: readonly WireShape<HubEventEnvelope>[] = hubEventFixtures;
const workerInventory: WireShape<WorkerInventory> = workerInventoryFixture;
const taskReads: readonly WireShape<TaskReadResponse>[] = taskReadFixtures;

/**
 * Every Hub event kind the store can publish. The typed record fails
 * typecheck when `HubEventKind` gains or loses a member, and the fixture must
 * carry exactly this set at runtime.
 */
const HUB_EVENT_KIND_COVERAGE: Record<HubEventKind, true> = {
  "task.created": true,
  "task.queued": true,
  "task.updated": true,
  "task.dispatched": true,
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

function keysOf(value: object): string[] {
  return Object.keys(value).sort();
}

/**
 * Exhaustive literal unions that cross the wire. `Record<Union, true>` fails typecheck when
 * the union gains or loses a member, so the Web contract cannot silently accept a Rust
 * enum value it does not model. Fixture values are asserted against these sets below.
 */
const TASK_STATUSES: Record<TaskStatus, true> = {
  draft: true,
  held: true,
  queued: true,
  dispatched: true,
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

const METRIC_SCOPES: Record<MetricScope, true> = {
  container: true,
  vm: true,
  host: true,
};

const METRICS_FRESHNESS: Record<MetricsFreshness, true> = {
  fresh: true,
  stale: true,
  neverReported: true,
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
};

function expectLiteral<T extends string>(
  values: Record<T, true>,
  value: string,
  label: string,
): void {
  expect(Object.keys(values), `${label} ${value}`).toContain(value);
}

describe("protocol fixtures match the Web wire interfaces", () => {
  it("TaskRecord carries the lifecycle stamps and execution preference", () => {
    expect(keysOf(taskRecord)).toEqual([
      "activityCount",
      "archivedAtMs",
      "blockedBy",
      "cancelReason",
      "cancelState",
      "claimedAtMs",
      "claimedWorkerId",
      "createdAtMs",
      "deliverable",
      "depth",
      "executorKind",
      "finishedAtMs",
      "id",
      "kind",
      "ownerWorkerId",
      "progress",
      "rootTaskId",
      "run",
      "slotId",
      "status",
      "subtree",
      "task",
      "terminalAtMs",
      "updatedAtMs",
    ]);
    expect(keysOf(taskRecord.task)).toEqual([
      "clientRef",
      "dependencies",
      "execution",
      "expectedOutput",
      "externalReferences",
      "input",
      "kind",
      "metadata",
      "parentTaskId",
      "prompt",
      "routing",
      "sourceTaskId",
      "spaceId",
      "tags",
      "title",
    ]);
    expect(keysOf(taskRecord.task.execution)).toEqual([
      "parameters",
      "preferredModel",
      "timeoutSeconds",
    ]);
    expect(keysOf(taskRecord.deliverable)).toEqual([
      "artifacts",
      "links",
      "result",
      "summary",
    ]);
    expect(taskRecord.terminalAtMs).not.toBeNull();
    expect(taskRecord.archivedAtMs).not.toBeNull();
  });

  it("distinguishes a derived group from a finished execution and preserves paging", () => {
    expect(taskRecord.kind).toBe("execution");
    expect(group.kind).toBe("coordination");
    expect(group.task.kind).toBe(group.kind);
    expect(group.status).toBe("finished");
    expect(group.terminalAtMs).toBeNull();
    expect(group.subtree.cancelled).toBeGreaterThan(0);
    for (const task of snapshot.tasks) {
      if (task.kind === "coordination") expectLiteral(GROUP_STATES, task.status, "coordination status");
      else expectLiteral(TASK_STATUSES, task.status, "execution status");
    }
    expect(page.truncated).toBe(true);
    expect(page.nextCursor).toBeTruthy();
    expect(keysOf(page)).toEqual(["nextCursor", "tasks", "totalTasks", "truncated"]);
  });

  it("fixture literal values stay inside the Web wire unions", () => {
    expectLiteral(TASK_STATUSES, taskRecord.status, "TaskRecord.status");
    if (taskRecord.executorKind !== null) {
      expectLiteral(EXECUTOR_KINDS, taskRecord.executorKind, "TaskRecord.executorKind");
    }
    if (taskRecord.cancelState !== null) {
      expectLiteral(CANCEL_STATES, taskRecord.cancelState, "TaskRecord.cancelState");
    }
    expectLiteral(TASK_STATUSES, snapshotTaskSummary.status, "SnapshotTaskSummary.status");
    if (snapshotTaskSummary.cancelState !== null) {
      expectLiteral(
        CANCEL_STATES,
        snapshotTaskSummary.cancelState,
        "SnapshotTaskSummary.cancelState",
      );
    }
    const worker = snapshot.workers[0];
    expectLiteral(WORKER_APPROVALS, worker.approval, "SnapshotWorker.approval");
    expectLiteral(PERMISSION_TIERS, worker.permissionTier, "SnapshotWorker.permissionTier");
    expectLiteral(METRICS_FRESHNESS, worker.metrics.freshness, "WorkerMetricsSummary.freshness");
    if (worker.metrics.latest !== null) {
      expectLiteral(METRIC_SCOPES, worker.metrics.latest.scope, "WorkerMetricSample.scope");
    }
    for (const executor of worker.inventory!.executors) {
      expectLiteral(EXECUTOR_KINDS, executor.kind, "ExecutorInventory.kind");
    }
    // The Activity timeline's closed kind set is part of the same wire contract.
    expect(activityPage.items.map(({ kind }) => kind).sort()).toEqual(Object.keys(ACTIVITY_KINDS).sort());
  });

  it("SnapshotTaskSummary exposes the archive stamp but not the detail-only terminal stamp", () => {
    expect(keysOf(snapshotTaskSummary)).toEqual([
      "activityCount",
      "archivedAtMs",
      "blockedBy",
      "cancelState",
      "claimedWorkerId",
      "createdAtMs",
      "dependencies",
      "depth",
      "executorKind",
      "finishedAtMs",
      "id",
      "kind",
      "parentTaskId",
      "progressSummary",
      "rootTaskId",
      "slotId",
      "sourceTaskId",
      "spaceId",
      "status",
      "subtree",
      "title",
      "updatedAtMs",
    ]);
    expect(snapshotTaskSummary).toHaveProperty("archivedAtMs");
    expect(
      snapshotTaskSummary.archivedAtMs === null ||
        typeof snapshotTaskSummary.archivedAtMs === "number",
    ).toBe(true);
    expect(snapshotTaskSummary).not.toHaveProperty("terminalAtMs");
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
    expect(keysOf(snapshot.workers[0].metrics)).toEqual(["freshness", "latest"]);
    expect(keysOf(snapshot.workers[0].metrics.latest!)).toEqual([
      "acceptedAtMs",
      "cpu",
      "disk",
      "intervalMs",
      "memory",
      "sampleSeq",
      "sampledAtMs",
      "scope",
    ]);
    expect(keysOf(snapshot.workers[0].metrics.latest!.cpu)).toEqual([
      "capacityCores",
      "usageCores",
    ]);
    expect(keysOf(snapshot.workers[0].metrics.latest!.memory)).toEqual([
      "capacityBytes",
      "usedBytes",
    ]);
    expect(keysOf(snapshot.workers[0].metrics.latest!.disk)).toEqual([
      "availableBytes",
      "readBytesPerSecond",
      "totalBytes",
      "writeBytesPerSecond",
    ]);
    expect(keysOf(snapshot.workers[0].inventory!)).toEqual([
      "capabilities",
      "executors",
      "slots",
    ]);
    expect(keysOf(snapshot.tasks[0])).toEqual(keysOf(snapshotTaskSummary));
  });

  it("TaskReadResponse models the Rust untagged full/related union", () => {
    const [full, related] = taskReads;
    expect(keysOf(full)).toEqual(["executionState", "related", "relatedTruncated", "task"]);
    expect(keysOf(related)).toEqual(["summary"]);
    expect("summary" in full).toBe(false);
    expect("summary" in related).toBe(true);
    if (!("task" in full)) {
      throw new Error("the full Task read fixture lost its task");
    }
    expect(keysOf(full.task)).toEqual(keysOf(taskRecord));
    expect(full.task.task.execution.completionPolicy).toBe("manual");
    expect(full.executionState).toBe("idle");
  });

  it("WorkerInventory keeps its camelCase keys", () => {
    expect(keysOf(workerInventory)).toEqual([
      "capabilities",
      "executors",
      "slots",
    ]);
    expect(keysOf(workerInventory.executors[0])).toEqual(["kind", "models"]);
  });

  it("hub-event fixture covers every HubEventKind exactly once", () => {
    expect(hubEvents).toHaveLength(Object.keys(HUB_EVENT_KIND_COVERAGE).length);
    expect(hubEvents.map((event) => event.kind).sort()).toEqual(
      Object.keys(HUB_EVENT_KIND_COVERAGE).sort(),
    );
    for (const event of hubEvents) {
      expect(keysOf(event)).toEqual(["createdAtMs", "kind", "payload"]);
    }
    const kinds = new Set(hubEvents.map((event) => event.kind));
    expect(kinds.has("task.archive")).toBe(true);
    expect(kinds.has("settings.security_trust")).toBe(true);
  });
});
