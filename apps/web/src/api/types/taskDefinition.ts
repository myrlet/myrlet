import type { SpaceId, TaskId, WorkerId } from "./ids";

/**
 * The ten Hub-owned Task states. `finished` is ordinary completion,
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
export interface TaskExecutionHints {
  preferredModel?: string | null;
  timeoutSeconds?: number | null;
  /**
   * When the Worker begins closing the live native execution (`auto` or `manual`).
   * Omitted means `auto`, automatic closing on settlement.
   */
  completionPolicy?: ExecutionCompletionPolicy;
  parameters?: Record<string, unknown>;
}

/** Execution completion policy; omitted `completionPolicy` means `auto`. */
export type ExecutionCompletionPolicy = "auto" | "manual";

/** Condition that satisfies one declared sibling dependency. */
export type DependencyCondition = "finished" | "idle";

/** Claim ordering priority; an omitted `TaskDefinition.priority` means `normal`. */
export type TaskPriority = "high" | "normal" | "low";

/** One declared sibling dependency and the durable condition that satisfies it. */
export interface Dependency {
  taskId: TaskId;
  condition: DependencyCondition;
}

/** Immutable client-supplied Task fields. Only the Hub decides claim order. */
export interface TaskDefinition {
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
