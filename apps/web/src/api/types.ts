/**
 * Wire DTOs for the Myrlet Hub Admin API.
 *
 * Mirrors the contract in `docs/architecture/` (Task model, Hub API, Harness
 * integration activity capture, Authorization capability list) exactly: every
 * JSON object uses `camelCase` keys and enum values match serde's emitted
 * variants (`snake_case` for statuses, `toolCall` for the one camelCase kind). Identifiers are opaque strings on the wire (`taskId`,
 * `workerId`, `slotId`).
 *
 * These are *facts*. Do not model success/failure verdicts here — Hub does not
 * own them. Progress counts are the Harness's own report, never derived.
 */

export type TaskId = string;
export type WorkerId = string;
export type SlotId = string;
export type SpaceId = string;

/* --------------------------------------------------------------------- */
/* Task                                                                   */
/* --------------------------------------------------------------------- */

/**
 * The six Hub-owned Task states; no `running` and no success/failure verdict.
 * A `draft` captures work without authorizing execution; only an explicit
 * manual trigger releases it.
 */
export type TaskStatus =
  | "draft"
  | "held"
  | "queued"
  | "dispatched"
  | "finished"
  | "cancelled";

/** Derived per-status counts for a Task subtree; never changes the Parent's status. */
export interface SubtreeCounts {
  total: number;
  draft: number;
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
 * without Hub interpretation. `preferredModel` is absent for the Harness
 * default; an explicit value is passed to Claude Code, Codex, or Pi as
 * `--model`.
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
  spaceId: SpaceId;
  tags: string[];
  title: string;
  prompt: string;
  input: unknown;
  expectedOutput: unknown;
  externalReferences: string[];
  routing: TaskRoutingHints;
  execution: TaskExecutionHints;
  /**
   * Draft-only manual-repeat setting; absent means false. A repeat draft's
   * authorized manual trigger creates one successor draft.
   */
  repeat?: boolean;
  metadata: Record<string, unknown>;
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
  /** Required estimate of this step's duration in minutes; minimum 1. */
  estimateMin: number;
  /** Actual start in nonnegative Unix milliseconds; absent when unknown. */
  startedAtMs?: number | null;
  /** Myrlet-recorded actual end in nonnegative Unix milliseconds; absent when unknown. */
  endedAtMs?: number | null;
}

/**
 * Derived counts from the latest accepted report (Task lists and the Snapshot).
 * `percentage` is `null` for an accepted empty plan; there is no whole-Task
 * estimate or countdown.
 */
export interface ProgressSummary {
  /** Steps whose status is `done` or `skipped`. */
  resolvedSteps: number;
  totalSteps: number;
  percentage: number | null;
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

/** The eleven closed Activity kinds; each selects exactly one typed `data` payload. */
export type ActivityKind =
  | "lifecycle"
  | "message"
  | "reasoning"
  | "command"
  | "fileRead"
  | "fileChange"
  | "toolCall"
  | "backgroundTask"
  | "notification"
  | "error"
  | "unknown";

/** Lifecycle status of one logical item; `incomplete` means the observation ended early. */
export type ActivityStatus = "running" | "completed" | "incomplete";

export type LifecycleScope = "session" | "agent" | "turn";
export type LifecyclePhase = "start" | "end" | "settled";
export type MessageRole = "assistant" | "user" | "system";
export type FileAction = "create" | "modify" | "delete" | "rename" | "unknown";

/** The oversized-item placeholder; it replaces any kind's ordinary payload. */
export interface OmittedData {
  omittedBytes: number;
}

export interface LifecycleData {
  scope: LifecycleScope;
  phase: LifecyclePhase;
  stopReason?: string | null;
  willRetry?: boolean | null;
  aborted?: boolean | null;
}

export interface MessageData {
  role: MessageRole;
  status: ActivityStatus;
  text: string;
  isSynthetic?: boolean | null;
}

export interface ReasoningData {
  status: ActivityStatus;
  /** Non-redacted reasoning text the provider emitted, distinct from a display summary. */
  text?: string | null;
  displaySummary?: string | null;
  durationMs?: number | null;
  estimatedTokens?: number | null;
}

export interface CommandData {
  status: ActivityStatus;
  durationMs?: number | null;
  isError?: boolean | null;
  progress?: string | null;
  command: string;
  stdout?: string | null;
  stderr?: string | null;
  output?: string | null;
  exitCode?: number | null;
}

export interface FileReadData {
  status: ActivityStatus;
  durationMs?: number | null;
  isError?: boolean | null;
  progress?: string | null;
  path?: string | null;
  startLine?: number | null;
  lineLimit?: number | null;
}

export interface FileChange {
  path: string;
  action: FileAction;
  oldPath?: string | null;
  addedLines?: number | null;
  deletedLines?: number | null;
}

export interface FileChangeData {
  status: ActivityStatus;
  durationMs?: number | null;
  isError?: boolean | null;
  progress?: string | null;
  files: FileChange[];
}

export interface ToolCallData {
  status: ActivityStatus;
  durationMs?: number | null;
  isError?: boolean | null;
  progress?: string | null;
  name: string;
  input?: unknown;
  output?: string | null;
}

export interface BackgroundTaskData {
  taskId: string;
  status: ActivityStatus;
  description?: string | null;
  reportedStatus?: string | null;
  summary?: string | null;
  durationMs?: number | null;
}

export interface NotificationData {
  text: string;
  action?: string | null;
  provider?: string | null;
  identifier?: string | null;
  url?: string | null;
}

export interface ErrorData {
  text: string;
  code?: string | null;
}

export interface UnknownData {
  count: number;
}

/** Common provenance shared by every Activity item; absent and null both mean unknown. */
export interface ActivityEnvelope {
  seq: number;
  /** The `seq` of a known logical parent item in this Task, when reported. */
  parentSeq?: number | null;
  /** Source time in Unix milliseconds; absent when the source provides none. */
  timestampMs?: number | null;
  sourceType?: string | null;
  sourceSubtype?: string | null;
  sourceId?: string | null;
}

/**
 * One Activity timeline item, ordered by `seq` and upserted by `(taskId, seq)`.
 *
 * Each kind's `data` may instead be an `OmittedData` placeholder when the item itself was too
 * large to upload; renderers must handle both.
 */
export type ActivityItem = ActivityEnvelope &
  (
    | { kind: "lifecycle"; data: LifecycleData | OmittedData }
    | { kind: "message"; data: MessageData | OmittedData }
    | { kind: "reasoning"; data: ReasoningData | OmittedData }
    | { kind: "command"; data: CommandData | OmittedData }
    | { kind: "fileRead"; data: FileReadData | OmittedData }
    | { kind: "fileChange"; data: FileChangeData | OmittedData }
    | { kind: "toolCall"; data: ToolCallData | OmittedData }
    | { kind: "backgroundTask"; data: BackgroundTaskData | OmittedData }
    | { kind: "notification"; data: NotificationData | OmittedData }
    | { kind: "error"; data: ErrorData | OmittedData }
    | { kind: "unknown"; data: UnknownData | OmittedData }
  );

/** `true` when `data` is the oversized-item placeholder rather than an ordinary payload. */
export function isOmitted(data: unknown): data is OmittedData {
  return (
    typeof data === "object" &&
    data !== null &&
    typeof (data as OmittedData).omittedBytes === "number"
  );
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

/** The Deliverable's Result part: the latest Harness-written Markdown and its digest. */
export interface DeliverableResult {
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
}

/** One external Link: a URL and an optional display title. */
export interface LinkMetadata {
  id: string;
  title: string | null;
  url: string;
}

/** The Task's one Deliverable: four independently updated parts. */
export interface Deliverable {
  /** Last Assistant text passively captured from Harness output. */
  summary: string | null;
  result: DeliverableResult | null;
  artifacts: ArtifactMetadata[];
  links: LinkMetadata[];
}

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
  /**
   * When the Hub first observed this Task terminal (`finished` or `cancelled`);
   * `null` only for legacy rows that predate the lifecycle stamp.
   */
  terminalAtMs: number | null;
  /**
   * When the Hub marked the terminal Task Archived, 24 hours after
   * `terminalAtMs`. Archived is a lifecycle attribute, not a `status`.
   */
  archivedAtMs: number | null;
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
  /** The Task's one Deliverable: Summary, Result, confirmed Artifacts, and Links. */
  deliverable: Deliverable;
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
  spaceId: SpaceId;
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

/**
 * `GET /v1/tasks/{id}` response: the Task within the caller's visibility.
 *
 * This mirrors the Rust `TaskReadResponse` untagged union exactly. A global
 * reader (the Web UI) receives the full `task` plus its one-hop `related`
 * summaries; a Worker reading a directly related Task receives only `summary`.
 */
export type TaskReadResponse =
  | {
      task: TaskRecord;
      /** One-hop related Tasks; empty for a global reader. */
      related: RelatedTaskSummary[];
      /** `true` when more related Tasks exist than the bounded response carries. */
      relatedTruncated: boolean;
    }
  | {
      /** Present only when the caller may read just a limited related summary. */
      summary: RelatedTaskSummary;
    };

/** `GET /v1/tasks/{id}/tree` response. */
export interface TaskTreeResponse {
  rootTaskId: TaskId;
  tasks: TaskRecord[];
  related: RelatedTaskSummary[];
  relatedTruncated: boolean;
  truncated: boolean;
}

/* --------------------------------------------------------------------- */
/* Live Task control                                                      */
/* --------------------------------------------------------------------- */

/** The Client-issued live operations; `status` is the read-only GET operation. */
export type ControlOperation = "pause" | "resume" | "append";

/** How an appended message reaches the Harness; `followUp` is the default. */
export type AppendDelivery = "steer" | "followUp";

/** The explicit answer to one control request. Never a success/failure verdict. */
export type ControlOutcome =
  | "accepted"
  | "rejected"
  | "unsupported"
  | "unavailable"
  | "uncertain";

/**
 * The closed reason/caveat vocabulary carried with an answer.
 * `heldByWorker` and `toolsMayContinue` are `accepted` caveats, not failures.
 */
export type ControlReason =
  | "taskNotDispatched"
  | "workerOffline"
  | "noLiveExecution"
  | "controlChannelLost"
  | "notInteractive"
  | "notSupported"
  | "closing"
  | "alreadyPaused"
  | "notPaused"
  | "pausePending"
  | "noActiveTurn"
  | "heldByWorker"
  | "toolsMayContinue"
  | "interruptUnconfirmed"
  | "nativeDeliveryUnknown"
  | "nativeRejected"
  | "waitExpired"
  | "queueFull"
  | "replyTimeout"
  | "connectionChanged"
  | "requestInFlight"
  | "controlBusy"
  | "requestIdReused";

/** The live operations the current native execution actually offers. */
export interface ControlCapabilities {
  pause: boolean;
  resume: boolean;
  steer: boolean;
  followUp: boolean;
  /** `false` (Codex) means Pause stops the agent turn but tool children may continue. */
  pauseStopsTools: boolean;
}

/** The transient local execution condition; not a Task state and never persisted. */
export type ExecutionCondition = "running" | "pausing" | "paused" | "closing";

/** The Worker's observation of its live execution after a request. */
export interface ExecutionControlState {
  capabilities: ControlCapabilities;
  condition: ExecutionCondition;
  /** A native turn is currently running. */
  turnActive: boolean;
  /** Worker-clock deadline of the bounded paused wait. */
  waitDeadlineMs?: number;
  /** Milliseconds left until `waitDeadlineMs`, measured when the Worker answered. */
  waitRemainingMs?: number;
  /** Messages handed to the Harness's own queue and not yet observed delivered. */
  queuedMessages: number;
  /** Messages the Worker holds for a later turn; lost if the Worker restarts. */
  heldMessages: number;
}

/** `POST /v1/tasks/{id}/control` body; `requestId` is the end-to-end idempotency key. */
export interface TaskControlRequest {
  requestId: string;
  operation: ControlOperation;
  /** Required for `append`; optional input of the continuing turn for `resume`. */
  message?: string;
  /** `append` only; defaults to `followUp` on the Hub. */
  delivery?: AppendDelivery;
}

/**
 * `POST` / `GET /v1/tasks/{id}/control` answer. A GET carries `operation: "status"`.
 * Nothing here is persisted or emitted as an event; re-read with GET.
 */
export interface TaskControlReply {
  taskId: TaskId;
  requestId: string;
  operation: ControlOperation | "status";
  outcome: ControlOutcome;
  delivery?: AppendDelivery;
  reason?: ControlReason;
  state?: ExecutionControlState;
}

/* --------------------------------------------------------------------- */
/* Worker inventory, attributes, capabilities, settings                   */
/* --------------------------------------------------------------------- */

/** Effective trust state of one enrolled Worker. */
export type WorkerApprovalStatus = "pending" | "approved" | "revoked";

/** Server-controlled permission tier of one Worker principal. */
export type PermissionTier = "worker" | "owner";

/**
 * One reported Executor: its kind and the operator-declared native model
 * strings. An empty `models` list means the Harness default.
 */
export interface ExecutorInventory {
  kind: ExecutorKind;
  models: string[];
}

/**
 * The reported scheduling inventory exactly as `worker.hello` reported it:
 * Slot count, capability names, and ordered Executors (first is default).
 */
export interface WorkerInventory {
  slots: number;
  capabilities: string[];
  executors: ExecutorInventory[];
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

/** One persistent logical Space grouping Tasks. */
export interface Space {
  /** Stable ASCII-token identifier; immutable. */
  id: SpaceId;
  /** Operator-facing display name; not unique. */
  name: string;
  createdAtMs: number;
  updatedAtMs: number;
}

/** `GET /v1/spaces` response: the whole catalog, id-ordered by the Hub. */
export interface SpaceListResponse {
  spaces: Space[];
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
 * Hub SSE event kinds emitted by the Hub store. Frames are invalidation hints,
 * never authoritative state: refresh the Snapshot or Task detail instead of
 * trusting the payload. `admin.*` frames only trigger server-side credential
 * revalidation; the Web never needs to refresh view state for them.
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
  | "task.deliverable"
  | "task.activity"
  | "task.archive"
  | "task.owner_changed"
  | "capability.changed"
  | "space.changed"
  | "worker.paired"
  | "worker.rotated"
  | "worker.revoked"
  | "worker.approved"
  | "worker.updated"
  | "worker.inventory_reported"
  | "settings.security_trust"
  | "admin.credential_revoked"
  | "admin.web_token_changed";

/** One invalidation hint replayed on the Hub SSE event stream. */
export interface HubEventEnvelope {
  seq: number;
  kind: HubEventKind;
  createdAtMs: number;
  payload: unknown;
}

/* --------------------------------------------------------------------- */
/* Scoped Prompts                                                        */
/* --------------------------------------------------------------------- */

/**
 * One configured Prompt in `GET /v1/prompts` (metadata only, never the body).
 * `id` is `hub`, `space:<spaceId>`, or `worker:<workerId>`.
 */
export interface PromptSummary {
  id: string;
  /** The scope-derived name: `myrlet`, the Space id, or the Worker id. */
  name: string;
  /** UTF-8 byte length of the stored text. */
  byteLength: number;
  /** True only for the Hub Prompt while it equals the shipped Myrlet default. */
  isDefault: boolean;
  createdAtMs: number;
  updatedAtMs: number;
}

/** `GET /v1/prompts` response: configured Prompts only, id-ordered. */
export interface PromptListResponse {
  prompts: PromptSummary[];
}

/** `GET`/`PUT /v1/prompts/{id}` response: one scoped Prompt with full text. */
export interface PromptRecord {
  id: string;
  name: string;
  text: string;
  /** True only for the Hub Prompt while it equals the shipped Myrlet default. */
  isDefault: boolean;
  createdAtMs: number;
  updatedAtMs: number;
}

/** `PUT /v1/prompts/{id}` request; the text is one Markdown document. */
export interface UpdatePromptRequest {
  text: string;
}

/** `DELETE /v1/prompts/{id}` response. */
export interface RemovePromptResponse {
  id: string;
  removed: true;
}

/* --------------------------------------------------------------------- */
/* Task commands                                                          */
/* --------------------------------------------------------------------- */

/** `POST /v1/tasks/{id}/cancel` request; `reason` is optional context. */
export interface CancelTaskRequest {
  reason?: string | null;
}

/** One declared prerequisite that keeps a Task `held`, with its current status. */
export interface BlockingDependency {
  taskId: TaskId;
  status: TaskStatus;
}

/* --------------------------------------------------------------------- */
/* Enrollment, credentials, health, errors                                */
/* --------------------------------------------------------------------- */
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
  /** Suggested remediation, when the Hub can name one. */
  hint?: string;
  /** The request field the Hub rejected, when it names one. */
  field?: string;
  /** The query or path parameter the Hub rejected, when it names one. */
  param?: string;
  /** Correlation id, present only on Hub 5xx responses. */
  requestId?: string;
  /** Present only on a permission-tier denial. */
  requiredTier?: PermissionTier | "admin";
  currentTier?: PermissionTier | "admin";
}

/** Process liveness probe body: the Hub identity fields the CLI binds to. */
export interface HealthResponse {
  status: string;
  hubId: string;
}

/** One pending Admin CLI Device Authorization request. */
export interface AdminDeviceRequestSummary {
  requestId: string;
  userCode: string;
  createdAtMs: number;
  expiresAtMs: number;
}

export interface AdminDeviceRequestListResponse {
  requests: AdminDeviceRequestSummary[];
}

/** One issued Admin CLI credential; never carries token material. */
export interface AdminCredentialSummary {
  credentialId: string;
  createdAtMs: number;
}

export interface AdminCredentialListResponse {
  credentials: AdminCredentialSummary[];
}
