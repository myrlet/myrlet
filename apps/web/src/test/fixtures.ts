/**
 * Shared Web test fixtures: controllable promises and the smallest wire-shaped
 * Task and Worker records the DOM regression tests need. Tests override only
 * the Hub facts the behavior under test reads.
 */

import type {
  Deliverable,
  RoundStats,
  SnapshotTaskSummaryFields,
  SnapshotTaskSummary,
  TaskDefinition,
  TaskRecord,
  TaskRecordFields,
  TaskTreeResponse,
  WorkerDetail,
  WorkerRecord,
} from "../api/types";

export interface Deferred<T> {
  readonly promise: Promise<T>;
  resolve: (value: T) => void;
  reject: (reason?: unknown) => void;
}

/** A fresh promise whose resolution or rejection is controlled by the test. */
export function deferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((settle, fail) => {
    resolve = settle;
    reject = fail;
  });
  return { promise, resolve, reject };
}

export function makeDeliverable(overrides: Partial<Deliverable> = {}): Deliverable {
  return { result: null, artifacts: [], links: [], ...overrides };
}

/** Round statistics with nothing observed yet. */
export function emptyRoundStats(overrides: Partial<RoundStats> = {}): RoundStats {
  return {
    current: null,
    observed: 0,
    settled: 0,
    completedSteps: 0,
    knownSteps: 0,
    activeMs: 0,
    usage: null,
    ...overrides,
  };
}

function definition(overrides: Partial<TaskDefinition> = {}): TaskDefinition {
  return {
    clientRef: null,
    parentTaskId: null,
    sourceTaskId: null,
    dependencies: [],
    spaceId: "general",
    tags: [],
    title: "Task",
    prompt: "",
    input: null,
    expectedOutput: null,
    externalReferences: [],
    routing: {},
    execution: {},
    metadata: {},
    ...overrides,
  };
}

/** Snapshot summary overrides. */
export type SnapshotOverrides = Partial<SnapshotTaskSummaryFields>;

export function makeSnapshot(id: string, overrides: SnapshotOverrides = {}): SnapshotTaskSummary {
  return {
    id,
    parentTaskId: null,
    rootTaskId: id,
    depth: 0,
    sourceTaskId: null,
    dependencies: [],
    blockedBy: [],
    spaceId: "general",
    priority: "normal",
    title: `Task ${id}`,
    status: "queued",
    createdAtMs: 1,
    updatedAtMs: 1,
    finishedAtMs: null,
    archivedAtMs: null,
    claimedWorkerId: null,
    slotId: null,
    executorKind: null,
    claimReleasedAtMs: null,
    cancelState: null,
    rounds: emptyRoundStats(),
    workerOnline: false,
    controlAvailable: false,
    activityCount: 0,
    subtree: {
      total: 1,
      draft: 0,
      held: 0,
      queued: 1,
      starting: 0,
      running: 0,
      idle: 0,
      closing: 0,
      finished: 0, failed: 0,
      cancelled: 0,
    },
    ...overrides,
  };
}

/**
 * Task record overrides. Unlike `Partial<TaskRecord>`, `task` accepts a partial
 * definition so a test can change one Task field without rebuilding it.
 */
type TaskRecordOverrides = Partial<Omit<TaskRecordFields, "task">> & {
  task?: Partial<TaskDefinition>;
};

export function makeTaskRecord(
  id: string,
  overrides: TaskRecordOverrides = {},
): TaskRecord {
  const { task: taskOverrides, ...recordOverrides } = overrides;
  return {
    id,
    rootTaskId: id,
    depth: 0,
    status: "queued",
    ownerWorkerId: null,
    createdByWorkerId: null,
    createdAtMs: 1,
    updatedAtMs: 1,
    terminalAtMs: null,
    archivedAtMs: null,
    finishedAtMs: null,
    task: definition({ title: `Task ${id}`, ...taskOverrides }),
    claimedWorkerId: null,
    slotId: null,
    executorKind: null,
    claimedAtMs: null,
    claimReleasedAtMs: null,
    cancelState: null,
    cancelReason: null,
    rounds: emptyRoundStats(),
    workerOnline: false,
    controlAvailable: false,
    lastRejectedRequestId: null,
    blockedBy: [],
    deliverable: makeDeliverable(),
    activityCount: 0,
    run: null,
    subtree: {
      total: 1,
      draft: 0,
      held: 0,
      queued: 1,
      starting: 0,
      running: 0,
      idle: 0,
      closing: 0,
      finished: 0, failed: 0,
      cancelled: 0,
    },
    ...recordOverrides,
  };
}

export function makeTree(
  rootTaskId: string,
  tasks: TaskRecord[],
  overrides: Partial<TaskTreeResponse> = {},
): TaskTreeResponse {
  return {
    rootTaskId,
    tasks,
    related: [],
    relatedTruncated: false,
    truncated: false,
    ...overrides,
  };
}

export function makeWorker(workerId: string, overrides: Partial<WorkerRecord> = {}): WorkerRecord {
  return {
    workerId,
    online: true,
    revoked: false,
    approval: "approved",
    permissionTier: "worker",
    draining: false,
    activeTasks: 0,
    name: null,
    inventory: { slots: 2, capabilities: [], executors: [{ kind: "claude", models: [] }], osFamily: null },
    unknownCapabilities: [],
    lastSeenAtMs: 1,
    metrics: { latest: null, freshness: "neverReported" },
    ...overrides,
  };
}

export function workerDetail(worker: WorkerRecord): WorkerDetail {
  return { worker, claimableTaskIds: [] };
}
