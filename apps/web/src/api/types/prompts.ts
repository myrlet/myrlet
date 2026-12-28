import type { SpaceId, WorkerId } from "./ids";
import type { TaskDefinition, TaskExecutionHints, TaskRoutingHints } from "./taskDefinition";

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
