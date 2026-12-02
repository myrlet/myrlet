import type {
  GlobalSnapshot,
  ProgressStep,
  ProgressSummary,
  SecurityTrustSettings,
  SnapshotTaskSummary,
  TaskRecord,
  WorkerDetail,
  WorkerRecord,
} from "../../api/types";

/** The three-step report from the architecture example, in index order. */
export function progressSteps(): ProgressStep[] {
  return [
    { index: 1, title: "Build Worker", status: "done", startedAtMs: 1_000, endedAtMs: 4_000 },
    {
      index: 2,
      title: "Run tests",
      status: "running",
      detail: "Checking reconnect",
      startedAtMs: 4_000,
      estimatedEndAtMs: 12_000,
    },
    { index: 3, title: "Review results", status: "pending" },
  ];
}

/** The Hub's derived summary for `progressSteps()`: 1 of 3 resolved, 15 s reported. */
export function progressSummary(overrides: Partial<ProgressSummary> = {}): ProgressSummary {
  return {
    resolvedSteps: 1,
    totalSteps: 3,
    percentage: 33,
    estimatedRemainingMs: 15_000,
    ...overrides,
  };
}

/** The Hub's default Security & Trust policy: Worker approval on. */
export function trustSettings(
  overrides: Partial<SecurityTrustSettings> = {},
): SecurityTrustSettings {
  return {
    requireWorkerApproval: true,
    ...overrides,
  };
}

/** A Snapshot Task summary with truthful defaults; override per test. */
export function taskSummary(
  overrides: Partial<SnapshotTaskSummary> & { id: string },
): SnapshotTaskSummary {
  return {
    parentTaskId: null,
    rootTaskId: overrides.id,
    depth: 1,
    sourceTaskId: null,
    dependencies: [],
    blockedBy: [],
    workspaceId: "general",
    title: overrides.id,
    status: "held",
    ownerWorkerId: null,
    createdAtMs: 1_700_000_000_000,
    updatedAtMs: 1_700_000_000_000,
    finishedAtMs: null,
    claimedWorkerId: null,
    slotId: null,
    executorKind: null,
    cancelState: null,
    progressSummary: null,
    activityCount: 0,
    subtree: { total: 1, held: 1, queued: 0, dispatched: 0, finished: 0, cancelled: 0 },
    ...overrides,
  };
}

/** One approved, enrolled Worker with a reported scheduling inventory. */
export function workerRecord(overrides: Partial<WorkerRecord> = {}): WorkerRecord {
  return {
    workerId: "wkr_00000000000a",
    online: true,
    revoked: false,
    approval: "approved",
    permissionTier: "worker",
    activeTasks: 0,
    name: null,
    roles: [],
    inventory: { slots: 2, capabilities: ["docker"], executorKinds: ["claude"] },
    unknownCapabilities: [],
    lastSeenAtMs: Date.now(),
    ...overrides,
  };
}

/** A Worker Detail for one Worker: the stored view plus claimable Task IDs. */
export function workerDetail(
  record: WorkerRecord = workerRecord(),
  overrides: Partial<WorkerDetail> = {},
): WorkerDetail {
  return {
    worker: record,
    claimableTaskIds: [],
    ...overrides,
  };
}

/**
 * A full Task record, so `GET /v1/tasks/{id}` can satisfy a selection.
 *
 * A summary that carries a Progress summary gets the matching step report here:
 * full detail carries the ordered steps, the summary carries only the counts.
 */
export function taskRecord(
  summary: SnapshotTaskSummary,
  steps: ProgressStep[] | null = summary.progressSummary === null ? null : progressSteps(),
): TaskRecord {
  return {
    id: summary.id,
    rootTaskId: summary.rootTaskId,
    depth: summary.depth,
    status: summary.status,
    ownerWorkerId: summary.ownerWorkerId,
    createdAtMs: summary.createdAtMs,
    updatedAtMs: summary.updatedAtMs,
    finishedAtMs: summary.finishedAtMs,
    claimedWorkerId: summary.claimedWorkerId,
    slotId: summary.slotId,
    executorKind: summary.executorKind,
    claimedAtMs: null,
    cancelState: summary.cancelState,
    cancelReason: null,
    progress: steps,
    blockedBy: summary.blockedBy,
    resultMarkdown: null,
    resultSha256: null,
    resultRecordedAtMs: null,
    harnessSummary: null,
    activityCount: summary.activityCount,
    run: null,
    subtree: summary.subtree,
    task: {
      clientRef: null,
      parentTaskId: summary.parentTaskId,
      sourceTaskId: summary.sourceTaskId,
      dependencies: summary.dependencies,
      workspaceId: summary.workspaceId,
      tags: [],
      title: summary.title,
      prompt: `Work on ${summary.title}.`,
      input: null,
      expectedOutput: null,
      externalReferences: [],
      routing: {},
      execution: {},
      metadata: {},
    },
  };
}

/** One Task per honest status, plus the Worker that makes the chrome whole. */
export function buildSnapshot(): GlobalSnapshot {
  const tasks: SnapshotTaskSummary[] = [
    taskSummary({
      id: "t1",
      title: "Ship release",
      status: "finished",
      subtree: { total: 1, held: 0, queued: 0, dispatched: 0, finished: 1, cancelled: 0 },
    }),
    taskSummary({ id: "t2", title: "Draft notes", status: "held" }),
    taskSummary({
      id: "t3",
      title: "Run tests",
      status: "queued",
      dependencies: ["t2"],
      subtree: { total: 1, held: 0, queued: 1, dispatched: 0, finished: 0, cancelled: 0 },
    }),
    taskSummary({
      id: "t4",
      title: "Publish",
      status: "dispatched",
      claimedWorkerId: "wkr_00000000000a",
      slotId: "slot-1",
      executorKind: "claude",
      progressSummary: progressSummary(),
      subtree: { total: 1, held: 0, queued: 0, dispatched: 1, finished: 0, cancelled: 0 },
    }),
    taskSummary({
      id: "t5",
      title: "Old plan",
      status: "cancelled",
      subtree: { total: 1, held: 0, queued: 0, dispatched: 0, finished: 0, cancelled: 1 },
    }),
  ];

  return {
    schemaVersion: "myrlet.snapshot/v1",
    generatedAtMs: 1_700_000_000_500,
    eventCursor: 12,
    tasksTruncated: false,
    totalTasks: tasks.length,
    workers: [workerRecord({ activeTasks: 1 })],
    tasks,
  };
}
