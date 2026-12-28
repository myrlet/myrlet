import type { TaskId } from "./ids";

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
