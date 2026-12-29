import type { SnapshotTaskSummary } from "./tasks";
import type { PermissionTier, WorkerRecord } from "./workers";

/** `GET /v1/health` response: liveness plus optional Hub build identity. */
export interface HubHealthResponse {
  status: string;
  version?: string;
  revision?: string;
}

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
