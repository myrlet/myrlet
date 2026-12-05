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
    workspaceId: "general",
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
    workspaceId: "general",
    title: `Task ${id}`,
    status: "queued",
    createdAtMs: 1,
    updatedAtMs: 1,
    finishedAtMs: null,
    claimedWorkerId: null,
    slotId: null,
    executorKind: null,
    cancelState: null,
    progressSummary: null,
    activityCount: 0,
    subtree: { total: 1, held: 0, queued: 1, dispatched: 0, finished: 0, cancelled: 0 },
    ...overrides,
  };
}

export function makeTaskRecord(id: string, overrides: Partial<TaskRecord> = {}): TaskRecord {
  return {
    id,
    rootTaskId: id,
    depth: 0,
    status: "queued",
    ownerWorkerId: null,
    createdAtMs: 1,
    updatedAtMs: 1,
    finishedAtMs: null,
    task: definition({ title: `Task ${id}` }),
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
    subtree: { total: 1, held: 0, queued: 1, dispatched: 0, finished: 0, cancelled: 0 },
    ...overrides,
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
    ...overrides,
  };
}

export function workerDetail(worker: WorkerRecord): WorkerDetail {
  return { worker, claimableTaskIds: [] };
}
