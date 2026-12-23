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

type TaskId = string;
type WorkerId = string;
type SlotId = string;
type SpaceId = string;

/* --------------------------------------------------------------------- */
/* Task                                                                   */
/* --------------------------------------------------------------------- */

/** Submission chooses the kind once; parentage never determines it. */
type TaskKind = "execution" | "coordination";

/**
 * The ten Hub-owned execution states. `finished` is ordinary completion,
 * `failed` is abnormal termination, and `cancelled` is explicit cancellation.
 *
 * A `draft` captures work without authorizing execution. Only an explicit
 * manual trigger releases it. `starting`, `running`, `idle`, and `closing` are
 * the claimed states: they hold the Task's claim and Slot, and `idle` is
 * availability between Rounds rather than evidence of completed work. `closing`
 * drains accepted work before Finish. `finished`, `failed`, and `cancelled` are terminal.
 */
export type TaskStatus =
  | "draft"
  | "held"
  | "queued"
  | "starting"
  | "running"
  | "idle"
  | "closing"
  | "finished"
  | "failed"
  | "cancelled";

/**
 * A coordination Task's state, derived by the Hub from all of its children on
 * every read. It has no lifecycle, claim, or terminal stamp of its own.
 */
export type CoordinationState = "pending" | "active" | "finished";

/**
 * The `kind` and `status` pair flattened onto every Task read projection. Branch
 * on `kind` first: `finished` exists in both vocabularies and means different things.
 */
export type TaskState =
  | { kind: "execution"; status: TaskStatus }
  | { kind: "coordination"; status: CoordinationState };

/**
 * Derived per-status counts of the executions in a Task subtree; never changes
 * the Parent's status. An execution counts itself; a coordination Task is not in
 * its own `total`.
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

/** Harness adapter kinds shipped in V1; the first configured kind is the default. */
export type ExecutorKind = "claude" | "codex" | "pi" | "acp" | "process";

/**
 * Routing constraints (`TaskRouting` on the wire): required capabilities are a
 * hard constraint, every other field is a soft preference.
 */
export interface TaskRoutingHints {
  requiredCapabilities?: string[];
  preferredWorkerId?: WorkerId | null;
  preferredExecutorKind?: ExecutorKind | null;
}

/**
 * Execution hints (`TaskExecution` on the wire) passed through to the Harness
 * without Hub interpretation. `preferredModel` is absent for the Harness
 * default; an explicit value is passed to Claude Code, Codex, or Pi as
 * `--model`.
 */
interface TaskExecutionHints {
  preferredModel?: string | null;
  timeoutSeconds?: number | null;
  /**
   * When the Worker begins closing the live native execution (`auto` or `manual`).
   * Omitted means `auto`, automatic closing on settlement.
   */
  completionPolicy?: ExecutionCompletionPolicy;
  parameters?: Record<string, unknown>;
}

/** Immutable client-supplied Task fields as serialized by Hub on Task reads. */
/** Execution completion policy; omitted `completionPolicy` means `auto`. */
export type ExecutionCompletionPolicy = "auto" | "manual";

/** One immutable suggested choice on a decision request. */
interface InboxChoice {
  id: string;
  label: string;
}

/** Explicit decision-request payload. Presence defines a decision request; absence is a notice. */
interface InboxDecision {
  choices: InboxChoice[];
}

type InboxResponder =
  | { kind: "admin" }
  | { kind: "worker"; workerId: WorkerId };

type ControlOutcome = "accepted" | "rejected" | "unsupported" | "unavailable" | "uncertain";

interface TaskControlReply {
  taskId: TaskId;
  requestId: string;
  operation: "append" | "interrupt" | "close";
  outcome: ControlOutcome;
  reason?: string | null;
  roundNumber?: number | null;
  startsRound: boolean;
}

interface InboxAnswer {
  choiceId?: string | null;
  text?: string | null;
  answeredBy: InboxResponder;
  answeredAtMs: number;
  appendResult: TaskControlReply;
}

export type AnswerInboxRequest =
  | { choiceId: string; text?: undefined }
  | { text: string; choiceId?: undefined };

/** Shared operator Inbox. Reading a message does not change the shared marker. */
export interface InboxMessage {
  id: string;
  senderWorkerId: WorkerId;
  taskId: TaskId;
  markdown: string;
  createdAtMs: number;
  readAtMs: number | null;
  decision?: InboxDecision | null;
  answer?: InboxAnswer | null;
  withdrawnAtMs?: number | null;
}

export interface InboxPage {
  messages: InboxMessage[];
  nextCursor: string | null;
}

export interface InboxTaskSummary {
  taskId: TaskId;
  pendingDecisionCount: number;
  unreadNoticeCount: number;
}

export interface InboxSummaryPage {
  tasks: InboxTaskSummary[];
  nextCursor: string | null;
}

/** Condition that satisfies one declared sibling dependency. */
export type DependencyCondition = "finished" | "idle";

/** Claim ordering priority; an omitted `TaskDefinition.priority` means `normal`. */
export type TaskPriority = "high" | "normal" | "low";

/** One declared sibling dependency and the durable condition that satisfies it. */
interface Dependency {
  taskId: TaskId;
  condition: DependencyCondition;
}

/** Older Hubs omit priority. Only the Hub decides claim order. */

export interface TaskDefinition {
  /** The submitted kind, repeated from the record's `kind`. */
  kind: TaskKind;
  clientRef: string | null;
  parentTaskId: TaskId | null;
  sourceTaskId: TaskId | null;
  dependencies: Dependency[];
  spaceId: SpaceId;
  /** Optional readable per-Space handle (unique across non-terminal Tasks). */
  handle?: string | null;
  /** Claim ordering priority; omitted on the wire means `normal`. */
  priority?: TaskPriority;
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
 * Harness cancellation answer relayed by a Worker. Never a claim of physical
 * termination: `uncertain` stays visible, `unsupported` stays honest.
 */
export type CancelState = "confirmed" | "failed" | "uncertain" | "unsupported";

/** Observation of one Harness-authored step; several steps may run at once. */
export type StepStatus = "pending" | "running" | "blocked" | "done" | "skipped";

/**
 * One step of the Round's latest accepted Harness Progress report, ordered by
 * `index`. Steps are Round-local; a Task has no authoritative whole-Task plan.
 */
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

/* --------------------------------------------------------------------- */
/* Rounds and their derived Task statistics                               */
/* --------------------------------------------------------------------- */

/** Why a Round ended; never a Task success or quality verdict. */
export type RoundEndReason = "idle" | "closed" | "interrupted" | "terminated" | "cancelled" | "timeout";

/**
 * Bounded Round statistics projected onto every Task read: derived by the Hub
 * from its Rounds, never stored as independent Task state. `current` names the
 * open Round, absent when no Round is open. `knownSteps` counts only steps the
 * Harness reported; it is not a whole-Task estimate. `activeMs` is measured
 * execution time across observed Rounds, distinct from elapsed wall time.
 */
export interface RoundStats {
  current: number | null;
  observed: number;
  settled: number;
  completedSteps: number;
  knownSteps: number;
  activeMs: number;
  /** Derived across attributable Rounds; `null` means no usage was reported. */
  usage: TokenUsage | null;
}

/** One Round identity and outcome in the ascending Task Round history. */
export interface RoundSummary {
  /** Completed tool calls observed for this Round. Missing telemetry differs from zero. */
  toolDurationMs?: number;
  toolCallCount?: number;
  toolErrorCount?: number;
  number: number;
  taskId: TaskId;
  startedAtMs: number;
  endedAtMs: number | null;
  reason: RoundEndReason | null;
  /** The idle input request that opened this Round, when it was correlated. */
  requestId: string | null;
  /** Usage attributed to this Round; `null` when the Harness reported none. */
  usage: TokenUsage | null;
  /** Steps whose status is `done` or `skipped` in this Round's latest report. */
  completedSteps: number;
  /** Steps in this Round's latest accepted report; `0` means none were reported. */
  knownSteps: number;
  /** Whether this Round captured a final result. */
  hasResult: boolean;
}
/** One Round's detail: its summary plus the latest plan and final result text. */
export interface RoundDetail extends RoundSummary {
  /** Latest accepted steps for this Round; `null` when none were reported. */
  progress: ProgressStep[] | null;
  /** The Round's final output; `null` when no complete result exists. */
  result: string | null;
}

/** `GET /v1/tasks/{id}/rounds?after=&limit=` response, ascending by `number`. */
export interface RoundPage {
  rounds: RoundSummary[];
  /** Pass as `after` for the next page; `null` on the last page. */
  nextAfter: number | null;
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

/** Lifecycle status of one logical item; `incomplete` means the observation ended early. */
export type ActivityStatus = "running" | "completed" | "incomplete";

type LifecycleScope = "session" | "agent" | "turn";
type LifecyclePhase = "start" | "end" | "settled";
type MessageRole = "assistant" | "user" | "system";

/** The oversized-item placeholder: only the encoded item size, no original kind. */
interface OmittedData {
  omittedBytes: number;
}

interface LifecycleData {
  scope: LifecycleScope;
  phase: LifecyclePhase;
  stopReason?: string | null;
  willRetry?: boolean | null;
  aborted?: boolean | null;
}

interface MessageData {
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

/**
 * A Harness tool call, including shell commands, file reads and edits. `name` is the Harness's
 * native display text; its vocabulary differs per Harness and never selects a renderer.
 */
export interface ToolCallData {
  category?: "shell" | "read" | "edit" | "write" | "mcp" | "other" | null;
  status: ActivityStatus;
  durationMs?: number | null;
  isError?: boolean | null;
  progress?: string | null;
  name: string;
  /** Structured tool input; file contents are removed before projection. */
  input?: unknown;
  output?: string | null;
  truncated?: boolean | null;
}

interface BackgroundTaskData {
  taskId: string;
  status: ActivityStatus;
  description?: string | null;
  reportedStatus?: string | null;
  summary?: string | null;
  durationMs?: number | null;
}

interface NotificationData {
  text: string;
  action?: string | null;
  provider?: string | null;
  identifier?: string | null;
  url?: string | null;
}

interface ErrorData {
  text: string;
  code?: string | null;
}

interface UnknownData {
  count: number;
}

/** `output`: the actual final native output for a Worker without Assistant messages. */
interface OutputData {
  text: string;
}

/** Common provenance shared by every Activity item; absent and null both mean unknown. */
interface ActivityEnvelope {
  seq: number;
  /** Evidence-backed source Round; absent and null both mean unknown. */
  roundNumber?: number | null;
  /** The `seq` of a known logical parent item in this Task, when reported. */
  parentSeq?: number | null;
  /** Source time in Unix milliseconds; absent when the source provides none. */
  timestampMs?: number | null;
  /** First Hub receipt time in Unix milliseconds; Hub-assigned and immutable after insert. */
  receivedAtMs?: number | null;
  sourceType?: string | null;
  sourceSubtype?: string | null;
  sourceId?: string | null;
}

/**
 * One Activity timeline item, ordered by `seq` and upserted by `(taskId, seq)`. `seq` has gaps,
 * and a later read can replace an item under the same `seq`.
 *
 * `kind` and `data` are one tagged pair. An individually oversized item is its own `omitted`
 * kind and does not keep its original kind.
 */
export type ActivityItem = ActivityEnvelope &
  (
    | { kind: "lifecycle"; data: LifecycleData }
    | { kind: "message"; data: MessageData }
    | { kind: "reasoning"; data: ReasoningData }
    | { kind: "toolCall"; data: ToolCallData }
    | { kind: "backgroundTask"; data: BackgroundTaskData }
    | { kind: "notification"; data: NotificationData }
    | { kind: "error"; data: ErrorData }
    | { kind: "unknown"; data: UnknownData }
    | { kind: "output"; data: OutputData }
    | { kind: "omitted"; data: OmittedData }
  );

/** Each Activity kind selects one of the wire payloads above. */
export type ActivityKind = ActivityItem["kind"];

/** `GET /v1/tasks/{id}/activity?after=<seq>&limit=<n>` response. Activity is Task-scoped. */
export interface TaskActivityResponse {
  taskId: TaskId;
  items: ActivityItem[];
  /**
   * Cursor to pass as `after` for the next page; `null` on the last page. A page can also end
   * at its byte bound below `limit`, so continue whenever this is set.
   */
  nextSeq: number | null;
  /** `true` when Activity items exist beyond this page. */
  truncated: boolean;
}

/* --------------------------------------------------------------------- */
/* Task records                                                           */
/* --------------------------------------------------------------------- */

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
export type TaskRecord = TaskRecordFields & TaskState;

/** Every Task record member except the flattened `kind` and `status` pair. */
export interface TaskRecordFields {
  id: TaskId;
  rootTaskId: TaskId;
  depth: number;
  /** Stored coordination owner metadata; never an authorization boundary. */
  ownerWorkerId: WorkerId | null;
  /** Immutable creator provenance recorded at submission. */
  createdByWorkerId: WorkerId | null;
  createdAtMs: number;
  updatedAtMs: number;
  /**
   * When the Hub first observed this execution terminal (`finished`, `failed`, or `cancelled`);
   * `null` for a coordination Task, even while it displays `finished`, and for
   * executions that have not reached a terminal state.
   */
  terminalAtMs: number | null;
  /**
   * When the Hub marked the terminal execution Archived, 24 hours after
   * `terminalAtMs`. Archived is a lifecycle attribute, not a `status`. Always
   * `null` for a coordination Task.
   */
  archivedAtMs: number | null;
  /** When the execution stored `finished`; always `null` for a coordination Task. */
  finishedAtMs: number | null;
  task: TaskDefinition;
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
export type SnapshotTaskSummary = SnapshotTaskSummaryFields & TaskState;

/** Every Snapshot Task summary member except the flattened `kind` and `status` pair. */
export interface SnapshotTaskSummaryFields {
  id: TaskId;
  parentTaskId: TaskId | null;
  rootTaskId: TaskId;
  depth: number;
  sourceTaskId: TaskId | null;
  dependencies: Dependency[];
  /** Dependencies that are not `finished`, so `held` has a visible reason. */
  blockedBy: BlockingDependency[];
  spaceId: SpaceId;
  /** Optional readable per-Space handle, unique across non-terminal Tasks. */
  handle?: string | null;
  /** Claim ordering priority; older Hubs may omit it. */
  priority?: TaskPriority;
  title: string;
  createdAtMs: number;
  updatedAtMs: number;
  finishedAtMs: number | null;
  /**
   * The Hub's once-written archival stamp; `null` before the maintenance sweep
   * archives it, and always `null` for a coordination Task.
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
type RelatedTaskSummary = RelatedTaskSummaryFields & TaskState;

/** Every related Task summary member except the flattened `kind` and `status` pair. */
interface RelatedTaskSummaryFields {
  id: TaskId;
  parentTaskId: TaskId | null;
  depth: number;
  dependencies: Dependency[];
  blockedBy: BlockingDependency[];
  title: string;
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

/** Bounded OS family of the environment running the Worker process; display metadata only. */
export type OsFamily = "linux" | "macos" | "windows" | "android" | "ios";

/**
 * The reported scheduling inventory exactly as `worker.hello` reported it:
 * Slot count, capability names, ordered Executors (first is default), and the
 * display-only OS family when the Worker could detect it.
 */
export interface WorkerInventory {
  slots: number;
  capabilities: string[];
  executors: ExecutorInventory[];
  osFamily?: OsFamily | null;
}

/** The execution boundary represented by one Worker resource sample. */
export type MetricScope = "container" | "vm" | "host";

/** Freshness of the latest accepted resource sample, independent of connectivity. */
export type MetricsFreshness = "fresh" | "stale" | "neverReported";

/** CPU observations in cores, never a precomputed percentage. */
interface CpuMetrics {
  usageCores: number | null;
  capacityCores: number | null;
}

/** Current memory usage and effective capacity at the execution boundary. */
interface MemoryMetrics {
  usedBytes: number | null;
  capacityBytes: number | null;
}

/** Disk capacity for `MYRLET_HOME`, plus attributable I/O rates. */
export interface DiskMetrics {
  totalBytes: number | null;
  availableBytes: number | null;
  readBytesPerSecond: number | null;
  writeBytesPerSecond: number | null;
}

/** One Worker resource observation. Unknown values are `null`; observed zero stays `0`. */
export interface WorkerMetricSample {
  sampleSeq: number;
  sampledAtMs: number;
  intervalMs: number;
  scope: MetricScope;
  cpu: CpuMetrics;
  memory: MemoryMetrics;
  disk: DiskMetrics;
}

/** One accepted sample with the Hub's separate ingestion timestamp. */
export interface WorkerMetricSampleRecord extends WorkerMetricSample {
  acceptedAtMs: number;
}

/** The latest sample projection carried by the Snapshot and Worker detail; never history. */
interface WorkerMetricsSummary {
  latest: WorkerMetricSampleRecord | null;
  freshness: MetricsFreshness;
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
  /** Hub-stored operational switch: while `true` this Worker claims no new Tasks. */
  draining: boolean;
  /** Active claims reported by the Hub; authoritative even when Snapshot tasks are truncated. */
  activeTasks: number;
  /** Admin-set display name; readers show a short `workerId` when it is absent. */
  name: string | null;
  /** Latest reported inventory, or `null` before the first report. */
  inventory: WorkerInventory | null;
  unknownCapabilities: string[];
  lastSeenAtMs: number | null;
  /** Latest accepted sample for this connection and Hub-computed freshness. */
  metrics: WorkerMetricsSummary;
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
  draining?: boolean;
}

/** `PATCH /v1/workers/{id}` response: the stored values, not a full Worker record. */
export interface WorkerUpdateResponse {
  workerId: WorkerId;
  permissionTier: PermissionTier;
  name: string | null;
  draining: boolean;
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

export type SpaceAccessLevel = "read" | "collaborate";

export interface SpaceGrant {
  spaceId: SpaceId;
  workerId: WorkerId;
  level: SpaceAccessLevel;
  createdAtMs: number;
  updatedAtMs: number;
}

export interface SpaceGrantList {
  spaceId: SpaceId;
  grants: SpaceGrant[];
}

export interface PutSpaceGrantRequest {
  level: SpaceAccessLevel;
}

export interface DeleteSpaceGrantResponse {
  spaceId: SpaceId;
  workerId: WorkerId;
  removed: boolean;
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

/** `POST /v1/spaces` request. */
export interface CreateSpaceRequest {
  id: SpaceId;
  name: string;
}

/** `PATCH /v1/spaces/{id}` request. */
export interface UpdateSpaceRequest {
  name: string;
}

/** `DELETE /v1/spaces/{id}` response. */
export interface DeleteSpaceResponse {
  id: SpaceId;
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
  generatedAtMs: number;
  tasksTruncated: boolean;
  totalTasks: number;
  workers: WorkerRecord[];
  tasks: SnapshotTaskSummary[];
}

/**
 * Hub SSE event kinds emitted by the Hub store and shared notification stream.
 * Frames are invalidation/notification hints, never authoritative state: refresh
 * the Snapshot or Task detail instead of trusting the payload.
 */
export type HubEventKind =
  | "task.created"
  | "task.queued"
  | "task.updated"
  | "task.lifecycle"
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
  | "worker.presence"
  | "settings.security_trust"
  | "admin.credential_issued"
  | "admin.credential_revoked"
  | "schedule.changed"
  | "admin.web_token_changed"
  | "inbox.changed"
  | "inbox.attention_required"
  | "chat.owner_mentioned"
  | "task.failed"
  | "worker.pending_approval"
  | "worker.offline"
  | "resyncRequired";

/** One live invalidation/notification hint. */
export interface HubEventEnvelope {
  kind: HubEventKind;
  createdAtMs: number;
  payload: unknown;
}

/** One positioned event on the Hub SSE stream. */
export interface HubStreamEvent extends HubEventEnvelope {
  eventSeq: number;
  epochId: string;
}

/* --------------------------------------------------------------------- */
/* Scoped Prompts                                                        */
/* --------------------------------------------------------------------- */

/**
 * One configured Prompt in `GET /v1/prompts` (metadata only, never the body).
 * `id` is `hub`, `space:<spaceId>`, `worker:<workerId>`, or a named key.
 */
export interface PromptSummary {
  id: string;
  /** The derived name: `myrlet`, the Space/Worker id, or the named key. */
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

/** `GET`/`PUT /v1/prompts/{id}` response: one scoped or named Prompt with full text. */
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
/* Roles (static Task blueprints)                                         */
/* --------------------------------------------------------------------- */

/** Static Role blueprint returned by `GET /v1/roles` and `GET`/`PUT /v1/roles/{name}`. */
export interface RoleRecord {
  name: string;
  description: string;
  promptKey: string | null;
  spaceId: SpaceId | null;
  tags: string[];
  routing: TaskRoutingHints;
  execution: TaskExecutionHints;
  createdAtMs: number;
  updatedAtMs: number;
}

export interface RoleListResponse {
  roles: RoleRecord[];
}

/** Bounded search snippets contain plain text and paired <mark> delimiters. */
export interface SearchResult {
  kind: "task" | "message" | "doc";
  id: string;
  spaceId: string | null;
  snippet: string;
  timestampMs: number;
}

export interface WebhookTestResponse {
  webhookId: string;
  eventId: string;
  statusCode: number | null;
  latencyMs: number;
  error: string | null;
}

export interface WebhookDeliveryReceipt extends WebhookTestResponse {
  eventType: string;
  attempts: number;
  timestampMs: number;
}

/* --------------------------------------------------------------------- */
/* Coordinator Documents & Space Board                                    */
/* --------------------------------------------------------------------- */

type DocumentAuthor =
  | { kind: "admin" }
  | { kind: "worker"; workerId: WorkerId };

/** Coordinator-only Markdown slot (`hub:memory`, `space:<id>:board`, `space:<id>:memory`). */
export interface DocumentRecord {
  id: string;
  spaceId: SpaceId | null;
  markdown: string;
  revision: number;
  updatedBy: DocumentAuthor | null;
  updatedAtMs: number | null;
}

export interface PutDocumentRequest {
  markdown: string;
  expectedRevision: number;
}

export interface DocumentRevision {
  revision: number;
  markdown: string;
  updatedBy: DocumentAuthor | null;
  savedAtMs: number;
}

export interface DocumentRevisionsResponse {
  revisions: DocumentRevision[];
}

/* --------------------------------------------------------------------- */
/* Space Chat & Unified Messages                                          */
/* --------------------------------------------------------------------- */

type MessageSenderKind = "task" | "owner" | "admin";
type MessageVisibility = "space" | "inbox_only";
type ChatDeliveryOutcome = "appended" | "skipped_finished" | "inbox" | "rate_limited" | "rejected";

interface ChatDelivery {
  target: string;
  outcome: ChatDeliveryOutcome;
  requestId?: string | null;
}

/** Space Chat message row (`visibility === "space"`) from the unified `messages` table. */
export interface SpaceMessage {
  id: string;
  spaceId: SpaceId;
  senderKind: MessageSenderKind;
  senderWorkerId?: WorkerId | null;
  taskId?: TaskId | null;
  markdown: string;
  createdAtMs: number;
  decision?: InboxDecision | null;
  answer?: InboxAnswer | null;
  withdrawnAtMs?: number | null;
  mentions: string[];
  deliveries: ChatDelivery[];
  inInbox: boolean;
  visibility: MessageVisibility;
}

export interface SpaceMessagesPage {
  messages: SpaceMessage[];
  nextCursor: string | null;
}

export interface PostSpaceMessageRequest {
  markdown: string;
}

/* --------------------------------------------------------------------- */
/* Standalone Schedules                                                   */
/* --------------------------------------------------------------------- */

/** Standalone Schedule record (`GET /v1/schedules`). */
export interface ScheduleRecord {
  id: string;
  name: string;
  enabled: boolean;
  nextTriggerAtMs: number | null;
  repeatEverySeconds: number | null;
  createdByWorkerId: WorkerId | null;
  createdAtMs: number;
  updatedAtMs: number;
  definition: Partial<TaskDefinition> & { title: string; prompt: string; spaceId?: SpaceId };
}

export interface ScheduleListResponse {
  schedules: ScheduleRecord[];
}

/* --------------------------------------------------------------------- */
/* Task commands                                                          */
/* --------------------------------------------------------------------- */

/**
 * One declared prerequisite that keeps a Task `held`, with its current status.
 * Dependencies only ever name executions.
 */
interface BlockingDependency {
  taskId: TaskId;
  status: TaskStatus;
  condition: DependencyCondition;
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
  /** Present on a Document optimistic-locking `409 Conflict`. */
  revision?: number;
}

/** One newly issued per-device Admin CLI credential; the secret is returned once. */
export interface IssueAdminCredentialResponse {
  credentialId: string;
  credential: string;
}

/** One issued Admin CLI credential; never carries token material. */
export interface AdminCredentialSummary {
  credentialId: string;
  createdAtMs: number;
}

export interface AdminCredentialListResponse {
  credentials: AdminCredentialSummary[];
  currentCredentialId?: string | null;
}
