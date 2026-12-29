import type { SlotId, SpaceId, TaskId, WorkerId } from "./ids";
import type { Dependency, DependencyCondition, ExecutorKind, TaskDefinition, TaskPriority, TaskStatus } from "./taskDefinition";
import type { RoundStats } from "./rounds";

/**
 * Derived per-status counts of the Tasks in a subtree; never changes the
 * Parent's status. A Task counts itself.
 */
interface SubtreeCounts {
  total: number;
  draft: number;
  held: number;
  queued: number;
  starting: number;
  running: number;
  idle: number;
  closing: number;
  finished: number;
  failed: number;
  cancelled: number;
}

/**
 * Harness cancellation answer relayed by a Worker. Never a claim of physical
 * termination: `uncertain` stays visible, `unsupported` stays honest.
 */
export type CancelState = "confirmed" | "failed" | "uncertain" | "unsupported";

/** How the final native Harness turn ended; never a Task success or quality verdict. */
export type RunEndOutcome = "completed" | "failed" | "interrupted";

/** One Harness process record; `sessionId` is observational only. */
interface RunRecord {
  executorKind: ExecutorKind;
  model: string | null;
  sessionId: string | null;
  startedAtMs: number | null;
  endedAtMs: number | null;
  /** The final native turn's ending; absent (null) means no conclusive evidence. */
  endOutcome?: RunEndOutcome | null;
}

/**
 * One declared prerequisite that keeps a Task `held`, with its current status.
 * Dependencies only ever name executions.
 */
interface BlockingDependency {
  taskId: TaskId;
  status: TaskStatus;
  condition: DependencyCondition;
}

export interface TaskEligibility {
  taskId: TaskId;
  claimable: boolean;
  blockedBy: BlockingDependency[];
  diagnostics: {
    onlineEligibleWorkerCount: number;
    missingCapabilities: string[];
    workerWithPreferredExecutorKindOnline: boolean | null;
    queuedForMs: number | null;
  };
}

/** The Task's actively maintained Markdown Result and its digest. */
interface DeliverableResult {
  markdown: string;
  /** Lowercase hex SHA-256 of the exact Markdown bytes. */
  sha256: string;
  recordedAtMs: number;
}

/** One confirmed Artifact's display metadata; the bytes download separately. */
export interface ArtifactMetadata {
  id: string;
  /** Original filename for display; never a storage path. */
  name: string;
  mediaType: string | null;
  sizeBytes: number;
  sha256: string;
  /** Source Round of the registration; absent and null both mean unknown. */
  sourceRoundNumber?: number | null;
}

/** One external Link: a URL and an optional display title. */
export interface LinkMetadata {
  id: string;
  title: string | null;
  url: string;
  /** Source Round of the registration; absent and null both mean unknown. */
  sourceRoundNumber?: number | null;
}

/**
 * The Task deliverables: one actively maintained Markdown Result, plus confirmed
 * Artifacts and Links. Rounds carry their own per-Round result; there is no
 * separate Task Summary.
 */
export interface Deliverable {
  result: DeliverableResult | null;
  artifacts: ArtifactMetadata[];
  links: LinkMetadata[];
}

/** Authoritative Hub-owned Task record returned by `GET /v1/tasks/{id}`. */
export type TaskRecord = TaskRecordFields;

/** Task record members. */
export interface TaskRecordFields {
  id: TaskId;
  rootTaskId: TaskId;
  depth: number;
  status: TaskStatus;
  /** Stored owner metadata; never an authorization boundary. */
  ownerWorkerId: WorkerId | null;
  /** Immutable creator provenance recorded at submission. */
  createdByWorkerId: WorkerId | null;
  createdAtMs: number;
  updatedAtMs: number;
  /**
   * When the Hub first observed this Task terminal (`finished`, `failed`, or `cancelled`), or
   * `null` while it has not reached a terminal state.
   */
  terminalAtMs: number | null;
  /**
   * When the Hub marked the terminal Task Archived, 24 hours after
   * `terminalAtMs`. Archived is a lifecycle attribute, not a `status`.
   */
  archivedAtMs: number | null;
  /** When the Task stored `finished`; `null` when it did not finish. */
  finishedAtMs: number | null;
  task: TaskDefinition & { role?: string | null };
  /** Claim fields committed by the one claim; all absent until a Worker claims it. */
  claimedWorkerId: WorkerId | null;
  slotId: SlotId | null;
  executorKind: ExecutorKind | null;
  claimedAtMs: number | null;
  /** When the protected claim was released; `null` while it is retained. */
  claimReleasedAtMs: number | null;
  cancelState: CancelState | null;
  cancelReason: string | null;
  /** Derived Round statistics; `null` only when Round rows are not loaded. */
  rounds: RoundStats;
  /** Current Worker connectivity; never proof of native execution termination. */
  workerOnline: boolean;
  /** Whether the Worker reports a reachable native control channel right now. */
  controlAvailable: boolean;
  /** The last idle input request the serialized driver rejected, when recorded. */
  lastRejectedRequestId: string | null;
  /** Dependencies that are not `finished`, with their status. */
  blockedBy: BlockingDependency[];
  /** The Task's one Markdown Result plus confirmed Artifacts and Links. */
  deliverable: Deliverable;
  activityCount: number;
  run: RunRecord | null;
  subtree: SubtreeCounts;
}

/** Bounded Task read model embedded in the Global Snapshot and the Task list. */
export type SnapshotTaskSummary = SnapshotTaskSummaryFields;

/** Snapshot Task summary members. */
export interface SnapshotTaskSummaryFields {
  id: TaskId;
  parentTaskId: TaskId | null;
  rootTaskId: TaskId;
  depth: number;
  status: TaskStatus;
  sourceTaskId: TaskId | null;
  dependencies: Dependency[];
  /** Dependencies that are not `finished`, so `held` has a visible reason. */
  blockedBy: BlockingDependency[];
  spaceId: SpaceId;
  /** Only an explicit Task role; not a Worker or executor label. */
  role?: string | null;
  /** Optional readable per-Space handle, unique across non-terminal Tasks. */
  handle?: string | null;
  /** Claim ordering priority; older Hubs may omit it. */
  priority?: TaskPriority;
  /** Resolved submit-time Role name; absent or null when the Task had no Role. */
  role?: string | null;
  title: string;
  createdAtMs: number;
  updatedAtMs: number;
  finishedAtMs: number | null;
  /**
   * The Hub's once-written archival stamp; `null` before the maintenance sweep archives it.
   */
  archivedAtMs: number | null;
  /** Claim summary; absent until a Worker claims the Task. */
  claimedWorkerId: WorkerId | null;
  slotId: SlotId | null;
  executorKind: ExecutorKind | null;
  /** When the protected claim was released; `null` while it is retained. */
  claimReleasedAtMs: number | null;
  /** The Worker's cancellation answer; `null` until one is reported. */
  cancelState: CancelState | null;
  /** Derived Round statistics, never stored as independent Task state. */
  rounds: RoundStats;
  /** Current Worker connectivity; never proof of native execution termination. */
  workerOnline: boolean;
  /** Whether the Worker reports a reachable native control channel right now. */
  controlAvailable: boolean;
  activityCount: number;
  subtree: SubtreeCounts;
}

/** GET /v1/tasks uses an opaque keyset cursor. A byte-limited page can be short. */
export interface TaskListResponse {
  tasks: SnapshotTaskSummary[];
  totalTasks: number;
  truncated: boolean;
  nextCursor: string | null;
}

/** Direction of a bounded Task tree read. */
export type TaskTreeDirection = "ancestors" | "descendants";

/**
 * Limited one-hop projection of a Task related to a Worker's claimed Task.
 *
 * The Web UI is Admin-only and always reads global Task records, so it normally sees an
 * empty list here; the shape exists so a Worker-tier client's response decodes cleanly.
 */
type RelatedTaskSummary = RelatedTaskSummaryFields;

/** Related Task summary members. */
interface RelatedTaskSummaryFields {
  id: TaskId;
  parentTaskId: TaskId | null;
  depth: number;
  status: TaskStatus;
  dependencies: Dependency[];
  blockedBy: BlockingDependency[];
  title: string;
}

/**
 * `GET /v1/tasks/{id}` response: the Task within the caller's visibility.
 * This mirrors the Rust `TaskReadResponse` DTO. Every successful Task read
 * carries the full `task` plus its one-hop `related` summaries.
 */
export interface TaskReadResponse {
  task: TaskRecord;
  /** One-hop related Tasks; empty for a global reader. */
  related: RelatedTaskSummary[];
  /** `true` when more related Tasks exist than the bounded response carries. */
  relatedTruncated: boolean;
}

/** `GET /v1/tasks/{id}/tree` response. */
export interface TaskTreeResponse {
  rootTaskId: TaskId;
  tasks: TaskRecord[];
  related: RelatedTaskSummary[];
  relatedTruncated: boolean;
  truncated: boolean;
}
