/**
 * Wire DTOs for the Myrlet Hub Admin API.
 *
 * Mirrors the contract in `docs/architecture/` (Task model, Hub API, Harness
 * integration activity capture, Authorization capability list) exactly: every
 * JSON object uses `camelCase` keys and every enum value is the `snake_case`
 * variant serde emits. Identifiers are opaque strings on the wire (`taskId`,
 * `workerId`, `slotId`).
 *
 * These are *facts*. Do not model success/failure verdicts here — Hub does not
 * own them. Progress counts are the Harness's own report, never derived.
 */

export type TaskId = string;
export type WorkerId = string;
export type SlotId = string;
export type WorkspaceId = string;

/* --------------------------------------------------------------------- */
/* Task                                                                   */
/* --------------------------------------------------------------------- */

/** The five Hub-owned Task states; no `running` and no success/failure verdict. */
export type TaskStatus = "held" | "queued" | "dispatched" | "finished" | "cancelled";

/** Derived per-status counts for a Task subtree; never changes the Parent's status. */
export interface SubtreeCounts {
  total: number;
  held: number;
  queued: number;
  dispatched: number;
  finished: number;
  cancelled: number;
}

/** Harness adapter kinds shipped in V1; the first configured kind is the default. */
export type ExecutorKind = "claude" | "codex" | "pi" | "process";

/**
 * Routing constraints (`TaskRouting` on the wire): required capabilities are a
 * hard constraint, every other field is a soft preference.
 */
export interface TaskRoutingHints {
  requiredCapabilities?: string[];
  preferredWorkerId?: WorkerId | null;
  preferredRole?: string | null;
  preferredExecutorKind?: ExecutorKind | null;
}

/**
 * Execution hints (`TaskExecution` on the wire) passed through to the Harness
 * without Hub interpretation. Omitted when the Harness has no native flag.
 */
export interface TaskExecutionHints {
  preferredModel?: string | null;
  timeoutSeconds?: number | null;
  parameters?: Record<string, unknown>;
}

/** Immutable client-supplied Task fields as serialized by Hub on Task reads. */
export interface TaskDefinition {
  clientRef: string | null;
  parentTaskId: TaskId | null;
  sourceTaskId: TaskId | null;
  dependencies: TaskId[];
  workspaceId: WorkspaceId;
  tags: string[];
  title: string;
  prompt: string;
  input: unknown;
  expectedOutput: unknown;
  externalReferences: string[];
  routing: TaskRoutingHints;
  execution: TaskExecutionHints;
  metadata: Record<string, unknown>;
}

/**
 * Task definition accepted by `POST /v1/tasks` and Task Bundle import.
 * Fields serde would default (`workspaceId` -> `"general"`) or treat as absent
 * (`Option`/`Vec`/maps) may be omitted; `title` and `prompt` are required.
 */
export interface TaskDefinitionInput {
  clientRef?: string | null;
  parentTaskId?: TaskId | null;
  sourceTaskId?: TaskId | null;
  dependencies?: TaskId[];
  workspaceId?: WorkspaceId;
  tags?: string[];
  title: string;
  prompt: string;
  input?: unknown;
  expectedOutput?: unknown;
  externalReferences?: string[];
  routing?: TaskRoutingHints;
  execution?: TaskExecutionHints;
  metadata?: Record<string, unknown>;
}

/**
 * Harness cancellation answer relayed by a Worker. Never a claim of physical
 * termination: `uncertain` stays visible, `unsupported` stays honest.
 */
export type CancelState = "confirmed" | "failed" | "uncertain" | "unsupported";

/** Observation of one Harness-authored step; several steps may run at once. */
export type StepStatus = "pending" | "running" | "blocked" | "done" | "skipped";

/** One step of the latest accepted Harness Progress report, ordered by `index`. */
export interface ProgressStep {
  /** Unique positive integer, stable across reports. */
  index: number;
  title: string;
  status: StepStatus;
  /** Optional Harness free-text note. */
  detail?: string | null;
  /** Actual start in nonnegative Unix milliseconds; absent when unknown. */
  startedAtMs?: number | null;
  /** Actual end in nonnegative Unix milliseconds; absent when unknown. */
  endedAtMs?: number | null;
  /** Harness estimate of this step's end; absent when unknown. */
  estimatedEndAtMs?: number | null;
}

/**
 * Derived counts from the latest accepted report (Task lists and the Snapshot).
 * `percentage` is `null` for an accepted empty plan; the estimate is passed
 * through as reported, including zero — never predicted or counted down.
 */
export interface ProgressSummary {
  /** Steps whose status is `done` or `skipped`. */
  resolvedSteps: number;
  totalSteps: number;
  percentage: number | null;
  estimatedRemainingMs: number | null;
}

/* --------------------------------------------------------------------- */
/* Activity and run record                                                */
/* --------------------------------------------------------------------- */

/** Normalized token totals; a value the Harness never emitted stays `null`. */
export interface TokenUsage {
  inputTokens: number | null;
  outputTokens: number | null;
  cacheReadTokens: number | null;
  cacheWriteTokens: number | null;
  reasoningTokens: number | null;
}

/** One Harness process record; `sessionId` is observational only. */
export interface RunRecord {
  executorKind: ExecutorKind;
  model: string | null;
  sessionId: string | null;
  startedAtMs: number | null;
  endedAtMs: number | null;
  usage: TokenUsage | null;
}

/** `prompt` is always `seq 0`; `message` and `toolCall` follow in emission order. */
export type ActivityKind = "prompt" | "message" | "toolCall";

/** A `toolCall` is `running` until paired, then `completed`, else `unknown`. */
export type ActivityStatus = "running" | "completed" | "unknown";

/** One Activity timeline item, ordered by `seq` and upserted by `(taskId, seq)`. */
export interface ActivityItem {
  seq: number;
  kind: ActivityKind;
  text?: string | null;
  name?: string | null;
  input?: string | null;
  output?: string | null;
  isError?: boolean | null;
  status?: ActivityStatus | null;
}

/** `GET /v1/tasks/{id}/activity` page, ordered by `seq`. */
export interface TaskActivityResponse {
  taskId: TaskId;
  items: ActivityItem[];
  /** Cursor to pass as `after` for the next page; present only when more items exist. */
  nextSeq?: number | null;
  /** `true` when Activity items exist beyond this page. */
  truncated: boolean;
}

/* --------------------------------------------------------------------- */
/* Task records                                                           */
/* --------------------------------------------------------------------- */

/** Authoritative Hub-owned Task record returned by `GET /v1/tasks/{id}`. */
export interface TaskRecord {
  id: TaskId;
  rootTaskId: TaskId;
  depth: number;
  status: TaskStatus;
  /** Stored owner; authority follows [Authorization — Task ownership]. */
  ownerWorkerId: WorkerId | null;
  createdAtMs: number;
  updatedAtMs: number;
  finishedAtMs: number | null;
  task: TaskDefinition;
  /** Claim fields committed by the one claim; all absent until `dispatched`. */
  claimedWorkerId: WorkerId | null;
  slotId: SlotId | null;
  executorKind: ExecutorKind | null;
  claimedAtMs: number | null;
  cancelState: CancelState | null;
  cancelReason: string | null;
  /**
   * Latest accepted Progress steps in index order; `null` before the first
   * report, `[]` for an explicitly empty plan. Hub stores no history.
   */
  progress: ProgressStep[] | null;
  /** Dependencies that are not `finished`, with their status. */
  blockedBy: BlockingDependency[];
  /** Latest Harness-written Markdown; independent of `finishedAtMs`. */
  resultMarkdown: string | null;
  resultSha256: string | null;
  /** When Hub last stored the result. */
  resultRecordedAtMs: number | null;
  /** Last assistant text captured from Harness output; never a Result or verdict. */
  harnessSummary: string | null;
  activityCount: number;
  run: RunRecord | null;
  subtree: SubtreeCounts;
}

/** Bounded Task read model embedded in the Global Snapshot. */
export interface SnapshotTaskSummary {
  id: TaskId;
  parentTaskId: TaskId | null;
  rootTaskId: TaskId;
  depth: number;
  sourceTaskId: TaskId | null;
  dependencies: TaskId[];
  /** Dependencies that are not `finished`, so `held` has a visible reason. */
  blockedBy: BlockingDependency[];
  workspaceId: WorkspaceId;
  title: string;
  status: TaskStatus;
  createdAtMs: number;
  updatedAtMs: number;
  finishedAtMs: number | null;
  /** Claim summary; absent until a Worker claims the Task. */
  claimedWorkerId: WorkerId | null;
  slotId: SlotId | null;
  executorKind: ExecutorKind | null;
  /** The Worker's cancellation answer; `null` until one is reported. */
  cancelState: CancelState | null;
  /** Derived Progress counts; `null` before any accepted report. */
  progressSummary: ProgressSummary | null;
  activityCount: number;
  subtree: SubtreeCounts;
}

/** Direction of a bounded Task tree read. */
export type TaskTreeDirection = "ancestors" | "descendants";

/**
 * Limited one-hop projection of a Task related to a Worker's claimed Task.
 *
 * The Web UI is Admin-only and always reads global Task records, so it normally sees an
 * empty list here; the shape exists so a Worker-tier client's response decodes cleanly.
 */
export interface RelatedTaskSummary {
  id: TaskId;
  parentTaskId: TaskId | null;
  depth: number;
  dependencies: TaskId[];
  blockedBy: BlockingDependency[];
  title: string;
  status: TaskStatus;
}

/** `GET /v1/tasks/{id}` response: the Task and its one-hop related summaries. */
export interface TaskReadResponse {
  task: TaskRecord | null;
  summary: RelatedTaskSummary | null;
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

/* --------------------------------------------------------------------- */
/* Worker inventory, attributes, capabilities, settings                   */
/* --------------------------------------------------------------------- */

/** Effective trust state of one enrolled Worker. */
export type WorkerApprovalStatus = "pending" | "approved" | "revoked";

/** Server-controlled permission tier of one Worker principal. */
export type PermissionTier = "worker" | "owner";

/**
 * The reported scheduling inventory exactly as `worker.hello` reported it:
 * Slot count, capability names, and ordered executor kinds (first is default).
 */
export interface WorkerInventory {
  slots: number;
  capabilities: string[];
  executorKinds: ExecutorKind[];
}

/**
 * One enrolled Worker: connectivity, approval, server-controlled tier, Hub-stored
 * display attributes, and the latest reported scheduling inventory.
 *
 * `unknownCapabilities` is derived by the Hub: reported names that are not in the
 * capability list. An unknown name can never match a Task requirement.
 */
export interface WorkerRecord {
  workerId: WorkerId;
  online: boolean;
  revoked: boolean;
  approval: WorkerApprovalStatus;
  permissionTier: PermissionTier;
  /** Active claims reported by the Hub; authoritative even when Snapshot tasks are truncated. */
  activeTasks: number;
  /** Admin-set display name; readers show a short `workerId` when it is absent. */
  name: string | null;
  /** Admin-set roles; used only for soft `preferredRole` matching. */
  roles: string[];
  /** Latest reported inventory, or `null` before the first report. */
  inventory: WorkerInventory | null;
  unknownCapabilities: string[];
  lastSeenAtMs: number | null;
}

/** `GET /v1/workers/{id}` response: the Admin view of one Worker. */
export interface WorkerDetail {
  worker: WorkerRecord;
  /** Present only in the Admin view. */
  permissionTier?: PermissionTier | null;
  /** Present only in the Admin view. */
  createdAtMs?: number | null;
  /** Present only in the Admin view. */
  rotatedAtMs?: number | null;
  /** Claimable Task IDs, oldest first; empty in the Owner view. */
  claimableTaskIds: TaskId[];
}

/** `PATCH /v1/workers/{id}` request; omitted fields keep their stored values. */
export interface WorkerUpdateRequest {
  permissionTier?: PermissionTier;
  name?: string;
  roles?: string[];
}

/** `PATCH /v1/workers/{id}` response: the stored values, not a full Worker record. */
export interface WorkerUpdateResponse {
  workerId: WorkerId;
  permissionTier: PermissionTier;
  name: string | null;
  roles: string[];
}

/** One persistent logical Workspace grouping Tasks and carrying reusable context. */
export interface Workspace {
  /** Stable ASCII-token identifier; immutable. */
  id: WorkspaceId;
  /** Operator-facing display name; not unique. */
  name: string;
  /** Optional reusable execution context; never rendered as a Task field. */
  prompt: string | null;
  createdAtMs: number;
  updatedAtMs: number;
}

/** `GET /v1/workspaces` response: the whole catalog, id-ordered by the Hub. */
export interface WorkspaceListResponse {
  workspaces: Workspace[];
}

/** `POST /v1/workspaces` request (Admin only). */
export interface CreateWorkspaceRequest {
  id: WorkspaceId;
  name: string;
  prompt?: string | null;
}

/** `PATCH /v1/workspaces/{id}` request; omitted fields keep stored values. */
export interface UpdateWorkspaceRequest {
  name?: string;
  /** Explicit `null` clears the prompt. */
  prompt?: string | null;
}

/** `DELETE /v1/workspaces/{id}` response. */
export interface DeleteWorkspaceResponse {
  id: WorkspaceId;
  removed: boolean;
}

/** One Admin-managed capability name that names an environment constraint. */
export interface Capability {
  name: string;
  description: string;
  createdAtMs: number;
}

/** `GET /v1/capabilities` response: the whole list, name-ordered by the Hub. */
export interface CapabilityListResponse {
  capabilities: Capability[];
}

/** `POST /v1/capabilities` request. */
export interface CreateCapabilityRequest {
  name: string;
  description: string;
}

/** `POST /v1/capabilities` response: the created capability. */
export interface CreateCapabilityResponse {
  capability: Capability;
}

/** `DELETE /v1/capabilities/{name}` response: the removed name and outcome. */
export interface RemoveCapabilityResponse {
  name: string;
  removed: boolean;
}

/** The one Hub-wide Security & Trust policy. */
export interface SecurityTrustSettings {
  requireWorkerApproval: boolean;
}

/** `PATCH /v1/settings/security-trust` request; omitted fields retain their values. */
export interface UpdateSecurityTrustRequest {
  requireWorkerApproval?: boolean;
}

/* --------------------------------------------------------------------- */
/* Snapshot and events                                                    */
/* --------------------------------------------------------------------- */

/** Consistent cluster-wide read model returned by `GET /v1/snapshot`. */
export interface GlobalSnapshot {
  /** Always `"myrlet.snapshot/v1"`. */
  schemaVersion: string;
  generatedAtMs: number;
  eventCursor: number;
  tasksTruncated: boolean;
  totalTasks: number;
  workers: WorkerRecord[];
  tasks: SnapshotTaskSummary[];
}

/**
 * Hub SSE event kinds. Frames are invalidation hints, never authoritative
 * state: refresh the Snapshot or Task detail instead of trusting the payload.
 */
export type HubEventKind =
  | "task.created"
  | "task.queued"
  | "task.updated"
  | "task.dispatched"
  | "task.finished"
  | "task.cancelled"
  | "task.cancel_reported"
  | "task.progress"
  | "task.result"
  | "task.activity"
  | "task.owner_changed"
  | "capability.changed"
  | "workspace.changed"
  | "worker.paired"
  | "worker.rotated"
  | "worker.revoked"
  | "worker.approved"
  | "worker.updated"
  | "worker.inventory_reported";

/** One invalidation hint replayed on the Hub SSE event stream. */
export interface HubEventEnvelope {
  seq: number;
  kind: HubEventKind;
  createdAtMs: number;
  payload: unknown;
}

/* --------------------------------------------------------------------- */
/* Task commands                                                          */
/* --------------------------------------------------------------------- */

/** One declared prerequisite that keeps a Task `held`, with its current status. */
export interface BlockingDependency {
  taskId: TaskId;
  status: TaskStatus;
}

/** Bounded Task summary page returned by `GET /v1/tasks`. */
export interface TaskListResponse {
  tasks: SnapshotTaskSummary[];
  totalTasks: number;
  truncated: boolean;
  /** Opaque cursor for the next page; `null` on the last page. */
  nextCursor?: string | null;
  eventCursor: number;
}

/** `POST /v1/tasks` response: the authorized Task and whether it became `queued`. */
export interface SubmitTaskResponse {
  task: TaskRecord;
  eligible: boolean;
}

/** Where a Task stands for a would-be claimer. */
export interface TaskEligibility {
  taskId: TaskId;
  claimable: boolean;
  blockedBy: BlockingDependency[];
  /** Read-only fleet hints explaining why a queued Task is unclaimed (Owner/Admin). */
  diagnostics?: EligibilityDiagnostics;
}

/** Read-only claimability hints accompanying `TaskEligibility`. */
export interface EligibilityDiagnostics {
  onlineEligibleWorkerCount: number;
  missingCapabilities: string[];
  workerWithPreferredRoleOnline: boolean | null;
  workerWithPreferredExecutorKindOnline: boolean | null;
  queuedForMs: number | null;
}

/* --------------------------------------------------------------------- */
/* Task Bundle import                                                     */
/* --------------------------------------------------------------------- */

/** One Task definition inside a Bundle import (`tasks[]` entry). */
export type TaskBundleItem = TaskDefinitionInput;

/** `POST /v1/task-bundles/import` request (1..=100 definitions). */
export interface TaskBundleImportRequest {
  tasks: TaskBundleItem[];
}

/** `POST /v1/task-bundles/import` response with resolved local references. */
export interface TaskBundleImportResponse {
  clientRefToTaskId: Record<string, TaskId>;
  tasks: TaskRecord[];
}

/* --------------------------------------------------------------------- */
/* Workers, enrollment, health, errors                                    */
/* --------------------------------------------------------------------- */

/** `GET /v1/workers` response. */
export interface ListWorkersResponse {
  workers: WorkerRecord[];
}

/** `POST /v1/enrollment-codes` request. */
export interface CreateEnrollmentCodeRequest {
  ttlSeconds?: number | null;
  suggestedWorkerId?: WorkerId | null;
}

/** `POST /v1/enrollment-codes` response. */
export interface CreateEnrollmentCodeResponse {
  enrollmentCode: string;
  expiresAtMs: number;
  suggestedWorkerId: WorkerId | null;
}

/** `POST /v1/workers/{id}/rotate` response. */
export interface RotateWorkerResponse {
  hubId: string;
  workerId: WorkerId;
  credential: string;
}

/** Stable error body; never leaks internal SQLite causes. */
export interface ErrorResponse {
  error: string;
  message: string;
  /** Present only on a permission-tier denial. */
  requiredTier?: PermissionTier | "admin";
  currentTier?: PermissionTier | "admin";
}

/** Process liveness probe body. */
export interface HealthResponse {
  status: string;
  version: string;
}
