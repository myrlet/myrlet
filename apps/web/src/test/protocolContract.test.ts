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
  CancelState,
  CapabilityListResponse,
  CoordinationState,
  ErrorResponse,
  ExecutorKind,
  GlobalSnapshot,
  HubEventEnvelope,
  HubEventKind,
  InboxPage,
  MetricScope,
  MetricsFreshness,
  PermissionTier,
  PromptListResponse,
  PromptRecord,
  RoundDetail,
  RoundEndReason,
  RoundPage,
  SecurityTrustSettings,
  SnapshotTaskSummary,
  SpaceAccessLevel,
  SpaceGrantList,
  SpaceListResponse,
  TaskActivityResponse,
  TaskEligibility,
  TaskListResponse,
  TaskPriority,
  TaskReadResponse,
  TaskRecord,
  TaskStatus,
  WorkerApprovalStatus,
  WorkerDetail,
  WorkerInventory,
} from "../api/types";

import activityFixture from "./fixtures/protocol/activity-page.json";
import capabilitiesFixture from "./fixtures/protocol/capabilities.json";
import errorFixture from "./fixtures/protocol/error.json";
import hubEventFixtures from "./fixtures/protocol/hub-event.json";
import inboxPageFixture from "./fixtures/protocol/inbox-page.json";
import promptRecordFixture from "./fixtures/protocol/prompt-record.json";
import promptsFixture from "./fixtures/protocol/prompts.json";
import roundDetailFixture from "./fixtures/protocol/round-detail.json";
import roundPageFixture from "./fixtures/protocol/round-page.json";
import securityTrustFixture from "./fixtures/protocol/security-trust.json";
import snapshotFixture from "./fixtures/protocol/snapshot.json";
import snapshotTaskSummaryFixture from "./fixtures/protocol/snapshot-task-summary.json";
import spaceGrantsFixture from "./fixtures/protocol/space-grants.json";
import spaceListFixture from "./fixtures/protocol/space-list.json";
import taskEligibilityFixture from "./fixtures/protocol/task-eligibility.json";
import taskListFixture from "./fixtures/protocol/task-list.json";
import taskReadFixtures from "./fixtures/protocol/task-read.json";
import coordinationFixture from "./fixtures/protocol/task-record-coordination.json";
import taskRecordFixture from "./fixtures/protocol/task-record.json";
import workerDetailFixture from "./fixtures/protocol/worker-detail.json";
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
const roundPage: WireShape<RoundPage> = roundPageFixture;
const roundDetail: WireShape<RoundDetail> = roundDetailFixture;
const inboxPage: WireShape<InboxPage> = inboxPageFixture;
const taskEligibility: WireShape<TaskEligibility> = taskEligibilityFixture;
const workerDetail: WireShape<WorkerDetail> = workerDetailFixture;
const spaceList: WireShape<SpaceListResponse> = spaceListFixture;
const spaceGrants: WireShape<SpaceGrantList> = spaceGrantsFixture;
const capabilities: WireShape<CapabilityListResponse> = capabilitiesFixture;
const prompts: WireShape<PromptListResponse> = promptsFixture;
const promptRecord: WireShape<PromptRecord> = promptRecordFixture;
const securityTrust: WireShape<SecurityTrustSettings> = securityTrustFixture;
const errorBody: WireShape<ErrorResponse> = errorFixture;

type StreamOnlyEventKind =
  | "inbox.attention_required"
  | "chat.owner_mentioned"
  | "task.failed"
  | "worker.pending_approval"
  | "worker.offline"
  | "resyncRequired";

/**
 * Every store-emitted Hub event kind. The typed record fails typecheck when
 * `HubEventKind` gains or loses a store member, and the shared fixture must
 * carry exactly this set at runtime. Stream-only resumable/notification events
 * are covered separately below because they are not store invalidations.
 */
const HUB_EVENT_KIND_COVERAGE: Record<Exclude<HubEventKind, StreamOnlyEventKind>, true> = {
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
  "worker.presence": true,
  "settings.security_trust": true,
  "admin.credential_issued": true,
  "admin.credential_revoked": true,
  "admin.web_token_changed": true,
  "schedule.changed": true,
  "inbox.changed": true,
};

const STREAM_ONLY_EVENT_KINDS: Record<StreamOnlyEventKind, true> = {
  "inbox.attention_required": true,
  "chat.owner_mentioned": true,
  "task.failed": true,
  "worker.pending_approval": true,
  "worker.offline": true,
  "resyncRequired": true,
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
  starting: true,
  running: true,
  idle: true,
  closing: true,
  finished: true,
  failed: true,
  cancelled: true,
};

const GROUP_STATES: Record<CoordinationState, true> = { pending: true, active: true, finished: true };

const CANCEL_STATES: Record<CancelState, true> = {
  confirmed: true,
  failed: true,
  uncertain: true,
  unsupported: true,
};

const TASK_PRIORITIES: Record<TaskPriority, true> = {
  high: true,
  normal: true,
  low: true,
};

const EXECUTOR_KINDS: Record<ExecutorKind, true> = {
  claude: true,
  codex: true,
  pi: true,
  acp: true,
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

const ROUND_END_REASONS: Record<RoundEndReason, true> = {
  idle: true,
  closed: true,
  interrupted: true,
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

const SPACE_ACCESS_LEVELS: Record<SpaceAccessLevel, true> = {
  read: true,
  collaborate: true,
};

function expectLiteral<T extends string>(
  values: Record<T, true>,
  value: string,
  label: string,
): void {
  expect(Object.keys(values), `${label} ${value}`).toContain(value);
}

describe("protocol fixtures match the Web wire interfaces", () => {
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
      "createdByWorkerId",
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
    // Round stats replace a stored Task-level progress/summary.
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
    // RunRecord keeps no usage; usage is normalized per Round.
    expect(taskRecord.run).not.toBeNull();
    expect(keysOf(taskRecord.run!)).not.toContain("usage");
    // The claim-release fact is a first-class record member, not derived from status.
    expect(taskRecord.claimReleasedAtMs).toBe(1797120298000);
    expect(taskRecord.terminalAtMs).not.toBeNull();
    expect(taskRecord.archivedAtMs).not.toBeNull();
  });

  it("distinguishes a derived group from an execution and preserves paging", () => {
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
    expectLiteral(TASK_PRIORITIES, snapshotTaskSummary.priority ?? "normal", "SnapshotTaskSummary.priority");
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
    for (const round of roundPage.rounds) {
      if (round.reason !== null) expectLiteral(ROUND_END_REASONS, round.reason, "RoundSummary.reason");
    }
    // The Activity timeline's closed kind set is part of the same wire contract.
    expect(activityPage.items.map(({ kind }) => kind).sort()).toEqual(
      Object.keys(ACTIVITY_KINDS).sort(),
    );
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
      "priority",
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
    expect(keysOf(snapshotTaskSummary.rounds)).toEqual(keysOf(taskRecord.rounds));
    expect(typeof snapshotTaskSummary.workerOnline).toBe("boolean");
    expect(typeof snapshotTaskSummary.controlAvailable).toBe("boolean");
  });

  it("GlobalSnapshot carries the worker and bounded Task read models", () => {
    expect(keysOf(snapshot)).toEqual([
      "generatedAtMs",
      "tasks",
      "tasksTruncated",
      "totalTasks",
      "workers",
    ]);
    expect(keysOf(snapshot.workers[0])).toEqual([
      "activeTasks",
      "approval",
      "draining",
      "inventory",
      "lastSeenAtMs",
      "metrics",
      "name",
      "online",
      "permissionTier",
      "revoked",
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
      "osFamily",
      "slots",
    ]);
    expect(keysOf(snapshot.tasks[0])).toEqual(keysOf(snapshotTaskSummary));
  });

  it("TaskReadResponse models the Rust untagged full/related union without executionState", () => {
    const [full, related] = taskReads;
    expect(keysOf(full)).toEqual(["related", "relatedTruncated", "task"]);
    expect(keysOf(related)).toEqual(["summary"]);
    expect("summary" in full).toBe(false);
    expect("summary" in related).toBe(true);
    if (!("task" in full)) {
      throw new Error("the full Task read fixture lost its task");
    }
    expect(keysOf(full.task)).toEqual(keysOf(taskRecord));
    expect(full.task.task.execution.completionPolicy).toBe("manual");
    expect(full).not.toHaveProperty("executionState");
  });

  it("RoundPage keeps the ascending summary shape", () => {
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
    expect(roundPage.rounds.map((round) => round.number)).toEqual([1, 2]);
    expect(roundPage.rounds[0].reason).toBe("idle");
    expect(roundPage.rounds[1].endedAtMs).toBeNull();
    expect(roundPage.nextAfter).toBe(2);
  });

  it("RoundDetail flattens its RoundSummary and adds Round-local progress and result", () => {
    const summaryKeys = keysOf(roundPage.rounds[0]);
    expect(keysOf(roundDetail)).toEqual(summaryKeys.concat(["progress", "result"]).sort());
    expect(roundDetail.number).toBe(roundPage.rounds[0].number);
    expect(roundDetail.taskId).toBe(roundPage.rounds[0].taskId);
    expect(roundDetail.reason).toBe("idle");
    expect(roundDetail.progress).not.toBeNull();
    expect(roundDetail.progress!.map((step) => step.index)).toEqual([1, 2]);
    expect(roundDetail.progress![0].status).toBe("done");
    expect(roundDetail.result).toBe("# Round 1\n\nVerification complete.");
  });

  it("WorkerInventory keeps its camelCase keys", () => {
    expect(keysOf(workerInventory)).toEqual([
      "capabilities",
      "executors",
      "osFamily",
      "slots",
    ]);
    expect(keysOf(workerInventory.executors[0])).toEqual(["kind", "models"]);
  });

  it("hub-event fixture covers every store HubEventKind exactly once", () => {
    expect(hubEvents).toHaveLength(Object.keys(HUB_EVENT_KIND_COVERAGE).length);
    expect(hubEvents.map((event) => event.kind).sort()).toEqual(
      Object.keys(HUB_EVENT_KIND_COVERAGE).sort(),
    );
    expect(Object.keys(STREAM_ONLY_EVENT_KINDS)).toHaveLength(6);
    for (const event of hubEvents) {
      expect(keysOf(event)).toEqual(["createdAtMs", "kind", "payload"]);
    }
    const kinds = new Set(hubEvents.map((event) => event.kind));
    expect(kinds.has("task.lifecycle")).toBe(true);
    expect(kinds.has("task.archive")).toBe(true);
    expect(kinds.has("settings.security_trust")).toBe(true);
  });

  it("InboxPage keeps the shared notice contract and opaque cursor", () => {
    expect(keysOf(inboxPage)).toEqual(["messages", "nextCursor"]);
    for (const message of inboxPage.messages) {
      expect(keysOf(message)).toEqual([
        "createdAtMs",
        "id",
        "markdown",
        "readAtMs",
        "senderWorkerId",
        "taskId",
      ]);
      expect(typeof message.createdAtMs).toBe("number");
      expect(typeof message.markdown).toBe("string");
    }
    expect(inboxPage.messages[0].readAtMs).toBeNull();
    expect(inboxPage.messages[1].readAtMs).toBe(1797120350000);
    expect(inboxPage.nextCursor).toBe("1797120300000:msg_fedcba9876543210fedcba9876543210");
  });

  it("TaskEligibility carries blocking dependencies and advisory diagnostics", () => {
    expect(keysOf(taskEligibility)).toEqual(["blockedBy", "claimable", "diagnostics", "taskId"]);
    expect(keysOf(taskEligibility.blockedBy[0])).toEqual(["condition", "status", "taskId"]);
    expect(keysOf(taskEligibility.diagnostics)).toEqual([
      "missingCapabilities",
      "onlineEligibleWorkerCount",
      "queuedForMs",
      "workerWithPreferredExecutorKindOnline",
    ]);
    expect(taskEligibility.claimable).toBe(false);
    expect(taskEligibility.diagnostics.queuedForMs).toBe(120000);
  });

  it("WorkerDetail wraps the shared Worker record with admin-only fields", () => {
    expect(keysOf(workerDetail)).toEqual([
      "claimableTaskIds",
      "createdAtMs",
      "rotatedAtMs",
      "worker",
    ]);
    expect(keysOf(workerDetail.worker)).toEqual(keysOf(snapshot.workers[0]));
    expect(keysOf(workerDetail.worker.inventory!)).toEqual(keysOf(workerInventory));
    expect(workerDetail.claimableTaskIds).toEqual(["ABCDEFGHJKMNPQ03"]);
  });

  it("Space catalog and grants keep their camelCase wire shapes", () => {
    expect(keysOf(spaceList)).toEqual(["spaces"]);
    expect(keysOf(spaceList.spaces[0])).toEqual(["createdAtMs", "id", "name", "updatedAtMs"]);
    expect(keysOf(spaceGrants)).toEqual(["grants", "spaceId"]);
    expect(keysOf(spaceGrants.grants[0])).toEqual([
      "createdAtMs",
      "level",
      "spaceId",
      "updatedAtMs",
      "workerId",
    ]);
    for (const grant of spaceGrants.grants) {
      expectLiteral(SPACE_ACCESS_LEVELS, grant.level, "SpaceGrant.level");
    }
  });

  it("Capability, Prompt and Security Trust DTOs match the Rust wire names", () => {
    expect(keysOf(capabilities)).toEqual(["capabilities"]);
    expect(keysOf(capabilities.capabilities[0])).toEqual([
      "createdAtMs",
      "description",
      "name",
    ]);
    expect(keysOf(prompts)).toEqual(["prompts"]);
    expect(keysOf(prompts.prompts[0])).toEqual([
      "byteLength",
      "createdAtMs",
      "id",
      "isDefault",
      "name",
      "updatedAtMs",
    ]);
    expect(keysOf(promptRecord)).toEqual([
      "createdAtMs",
      "id",
      "isDefault",
      "name",
      "text",
      "updatedAtMs",
    ]);
    expect(keysOf(securityTrust)).toEqual(["requireWorkerApproval"]);
    expect(promptRecord.text).toBe("Follow the release checklist.");
  });

  it("ErrorResponse keeps the stable error body and optional correction fields", () => {
    expect(keysOf(errorBody)).toEqual([
      "currentTier",
      "error",
      "hint",
      "message",
      "requiredTier",
    ]);
    expect(errorBody.requiredTier).toBe("admin");
    expect(errorBody.currentTier).toBe("owner");
  });
});
