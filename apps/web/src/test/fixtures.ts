/**
 * Shared Web test fixtures: the smallest wire-shaped Task and Worker records
 * the DOM regression tests need. Every field is a Hub fact; tests override only
 * the fields the behavior under test reads.
 */

import type {
  Deliverable,
  SnapshotTaskSummary,
  TaskDefinition,
  TaskRecord,
  TaskTreeResponse,
  WorkerDetail,
  WorkerRecord,
} from "../api/types";

export function makeDeliverable(overrides: Partial<Deliverable> = {}): Deliverable {
  return { summary: null, result: null, artifacts: [], links: [], ...overrides };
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

export function makeSnapshot(
  id: string,
  overrides: Partial<SnapshotTaskSummary> = {},
): SnapshotTaskSummary {
  return {
    id,
    parentTaskId: null,
    rootTaskId: id,
    depth: 0,
    sourceTaskId: null,
    dependencies: [],
    blockedBy: [],
    spaceId: "general",
    title: `Task ${id}`,
    status: "queued",
    createdAtMs: 1,
    updatedAtMs: 1,
    finishedAtMs: null,
    archivedAtMs: null,
    claimedWorkerId: null,
    slotId: null,
    executorKind: null,
    cancelState: null,
    progressSummary: null,
    activityCount: 0,
    subtree: { total: 1, draft: 0, held: 0, queued: 1, dispatched: 0, finished: 0, cancelled: 0 },
    ...overrides,
  };
}

/**
 * Task record overrides. Unlike `Partial<TaskRecord>`, `task` accepts a partial
 * definition so a test can change one Task field without rebuilding it.
 */
type TaskRecordOverrides = Omit<Partial<TaskRecord>, "task"> & {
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
    cancelState: null,
    cancelReason: null,
    progress: null,
    blockedBy: [],
    deliverable: makeDeliverable(),
    activityCount: 0,
    run: null,
    subtree: { total: 1, draft: 0, held: 0, queued: 1, dispatched: 0, finished: 0, cancelled: 0 },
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
    activeTasks: 0,
    name: null,
    roles: [],
    inventory: { slots: 2, capabilities: [], executors: [{ kind: "claude", models: [] }] },
    unknownCapabilities: [],
    lastSeenAtMs: 1,
    metrics: { latest: null, freshness: "neverReported" },
    ...overrides,
  };
}

export function workerDetail(worker: WorkerRecord): WorkerDetail {
  return { worker, claimableTaskIds: [] };
}
