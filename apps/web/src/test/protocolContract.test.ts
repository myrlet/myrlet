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
  CancelTaskRequest,
  GlobalSnapshot,
  HubEventEnvelope,
  HubEventKind,
  SnapshotTaskSummary,
  TaskReadResponse,
  TaskRecord,
  WorkerInventory,
} from "../api/types";

import cancelRequestFixture from "./fixtures/protocol/cancel-request.json";
import hubEventFixtures from "./fixtures/protocol/hub-event.json";
import snapshotFixture from "./fixtures/protocol/snapshot.json";
import snapshotTaskSummaryFixture from "./fixtures/protocol/snapshot-task-summary.json";
import taskReadFixtures from "./fixtures/protocol/task-read.json";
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
const taskRecord: WireShape<TaskRecord> = taskRecordFixture;
const snapshotTaskSummary: WireShape<SnapshotTaskSummary> = snapshotTaskSummaryFixture;
const snapshot: WireShape<GlobalSnapshot> = snapshotFixture;
const hubEvents: readonly WireShape<HubEventEnvelope>[] = hubEventFixtures;
const cancelRequest: WireShape<CancelTaskRequest> = cancelRequestFixture;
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
  "settings.security_trust": true,
  "admin.credential_revoked": true,
  "admin.web_token_changed": true,
};

function keysOf(value: object): string[] {
  return Object.keys(value).sort();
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
      "preferredSessionId",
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
    expect(taskRecord.task.execution.preferredSessionId).toBeTruthy();
  });

  it("SnapshotTaskSummary has no lifecycle stamp the Snapshot does not carry", () => {
    expect(keysOf(snapshotTaskSummary)).toEqual([
      "activityCount",
      "blockedBy",
      "cancelState",
      "claimedWorkerId",
      "createdAtMs",
      "dependencies",
      "depth",
      "executorKind",
      "finishedAtMs",
      "id",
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
    expect(snapshotTaskSummary).not.toHaveProperty("terminalAtMs");
    expect(snapshotTaskSummary).not.toHaveProperty("archivedAtMs");
  });

  it("GlobalSnapshot carries the worker and bounded Task read models", () => {
    expect(keysOf(snapshot)).toEqual([
      "eventCursor",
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
      "name",
      "online",
      "permissionTier",
      "revoked",
      "roles",
      "unknownCapabilities",
      "workerId",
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
    expect(keysOf(full)).toEqual(["related", "relatedTruncated", "task"]);
    expect(keysOf(related)).toEqual(["summary"]);
    expect("summary" in full).toBe(false);
    expect("summary" in related).toBe(true);
    if (!("task" in full)) {
      throw new Error("the full Task read fixture lost its task");
    }
    expect(keysOf(full.task)).toEqual(keysOf(taskRecord));
  });

  it("CancelTaskRequest and WorkerInventory keep their camelCase keys", () => {
    expect(keysOf(cancelRequest)).toEqual(["reason"]);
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
      expect(keysOf(event)).toEqual(["createdAtMs", "kind", "payload", "seq"]);
    }
    const kinds = new Set(hubEvents.map((event) => event.kind));
    expect(kinds.has("task.archive")).toBe(true);
    expect(kinds.has("settings.security_trust")).toBe(true);
  });
});
