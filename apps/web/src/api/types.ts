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

export type {
  TaskStatus,
  ExecutorKind,
  TaskRoutingHints,
  ExecutionCompletionPolicy,
  DependencyCondition,
  TaskPriority,
  TaskDefinition,
} from "./types/taskDefinition";
export type * from "./types/tasks";
export type * from "./types/rounds";
export type * from "./types/activity";
export type * from "./types/workers";
export type * from "./types/spaces";
export type * from "./types/messages";
export type * from "./types/prompts";
export type * from "./types/admin";
export type * from "./types/hub";
