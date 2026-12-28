import type { TaskId } from "./ids";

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

/** Normalized token totals; a value the Harness never emitted stays `null`. */
export interface TokenUsage {
  inputTokens: number | null;
  outputTokens: number | null;
  cacheReadTokens: number | null;
  cacheWriteTokens: number | null;
  reasoningTokens: number | null;
}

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
