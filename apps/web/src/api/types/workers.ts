import type { TaskId, WorkerId } from "./ids";
import type { ExecutorKind } from "./taskDefinition";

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

export interface CreateEnrollmentCodeRequest {
  ttlSeconds?: number | null;
  suggestedWorkerId?: WorkerId | null;
  autoApprove?: boolean;
}

/** `POST /v1/enrollment-codes` response. */
export interface CreateEnrollmentCodeResponse {
  enrollmentCode: string;
  expiresAtMs: number;
  suggestedWorkerId: WorkerId | null;
  autoApprove?: boolean;
}

/** `POST /v1/workers/{id}/rotate` response. */
export interface RotateWorkerResponse {
  workerId: WorkerId;
  credential: string;
}
