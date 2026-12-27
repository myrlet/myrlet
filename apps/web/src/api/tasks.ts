import type { HubClient } from "./client";
import { HubApiError } from "./http";
import { json, downloadBlob } from "./transport";
import type {
  GlobalSnapshot,
  RoundDetail,
  RoundPage,
  ScheduleListResponse,
  TaskActivityResponse,
  TaskEligibility,
  TaskListResponse,
  TaskReadResponse,
  TaskTreeDirection,
  TaskTreeResponse,
} from "./types";

export const tasks = {
  /** Primary read view: workers and bounded Task summaries. */
  async getSnapshot(signal?: AbortSignal): Promise<GlobalSnapshot> {
    const snapshot = await json<GlobalSnapshot>(this.baseUrl, "GET", "/v1/snapshot", { signal });
    if (!snapshot.tasksTruncated) return snapshot;
    // A Snapshot carries no list cursor. Start at the head of the list and replace
    // its entire Task slice, retaining the fleet from the same refresh.
    const page = await this.readTaskSummaries(undefined, signal);
    return { ...snapshot, tasks: page.tasks, tasksTruncated: page.truncated, totalTasks: page.totalTasks };
  },

  /** Keep the workspace within one list limit and a selected branch within one tree
   * limit. Follow the Hub cursor even when the byte budget stops a page early. */
  async readTaskSummaries(parentTaskId?: string, signal?: AbortSignal): Promise<TaskListResponse> {
    const limit = parentTaskId === undefined ? 2000 : 500;
    const tasks: TaskListResponse["tasks"] = [];
    let cursor: string | null = null;
    while (true) {
      const page: TaskListResponse = await json(this.baseUrl, "GET", "/v1/tasks", {
        query: { parentTaskId, cursor, limit: limit - tasks.length }, signal,
      });
      tasks.push(...page.tasks);
      if (!page.truncated || tasks.length >= limit) return { ...page, tasks };
      if (!page.nextCursor || page.nextCursor === cursor || page.tasks.length === 0) {
        throw new HubApiError(0, "InvalidResponse", "The Task list did not advance.");
      }
      cursor = page.nextCursor;
    }
  },

  /** Authoritative Task record, its claim, derived Round stats, and run record. */
  async getTask(taskId: string, signal?: AbortSignal): Promise<TaskReadResponse> {
    return json(this.baseUrl, "GET", `/v1/tasks/${encodeURIComponent(taskId)}`, { signal });
  },

  /**
   * One ascending page of the Task's Round history. Pass the previous page's
   * `nextAfter` as `after` to continue.
   */
  async getTaskRounds(
    taskId: string,
    after?: number | null,
    limit = 20,
    signal?: AbortSignal,
  ): Promise<RoundPage> {
    return json(this.baseUrl, "GET", `/v1/tasks/${encodeURIComponent(taskId)}/rounds`,
      { query: { after, limit }, signal },
    );
  },

  /** One Round's summary, latest plan, and final result text. */
  async getTaskRound(taskId: string, number: number, signal?: AbortSignal): Promise<RoundDetail> {
    return json(this.baseUrl, "GET", `/v1/tasks/${encodeURIComponent(taskId)}/rounds/${number}`, { signal });
  },

  /**
   * One page of the Task's Activity timeline, ordered by `seq`. Pass the
   * previous page's `nextSeq` as `after` to continue. Activity is not filtered
   * by Round.
   */
  async getTaskActivity(
    taskId: string,
    after?: number | null,
    limit = 100,
    signal?: AbortSignal,
  ): Promise<TaskActivityResponse> {
    return json(this.baseUrl, "GET", `/v1/tasks/${encodeURIComponent(taskId)}/activity`,
      { query: { after, limit }, signal },
    );
  },

  /**
   * Download one confirmed Artifact of a Task's Deliverable.
   * Returns `404 NotFound` when the Artifact is absent, unconfirmed, or unverifiable.
   */
  async getTaskArtifact(taskId: string, artifactId: string, signal?: AbortSignal): Promise<Blob> {
    return downloadBlob(
      this.baseUrl,
      `/v1/tasks/${encodeURIComponent(taskId)}/deliverable/artifacts/${encodeURIComponent(artifactId)}`,
      signal,
    );
  },

  /**
   * Download the raw uncompressed Harness stdout archive (`events.jsonl`) for a Task.
   * Returns `404 NotFound` when the archive is absent, unconfirmed, or expired.
   */
  async getTaskArchive(taskId: string, signal?: AbortSignal): Promise<Blob> {
    return downloadBlob(this.baseUrl, `/v1/tasks/${encodeURIComponent(taskId)}/archive`, signal);
  },

  /** Bounded ancestors or descendants of one Task (simple limit, no cursor). */
  async getTaskTree(
    taskId: string,
    direction: TaskTreeDirection = "descendants",
    maxDepth = 5,
    limit = 200,
    signal?: AbortSignal,
  ): Promise<TaskTreeResponse> {
    return json(this.baseUrl, "GET", `/v1/tasks/${encodeURIComponent(taskId)}/tree`,
      { query: { direction, maxDepth, limit }, signal },
    );
  },

  getTaskEligibility(id: string, signal?: AbortSignal): Promise<TaskEligibility> {
    return json(this.baseUrl, "GET", `/v1/tasks/${encodeURIComponent(id)}/eligibility`, { signal });
  },

  /** Read standalone Schedules for monitoring (Owner/Admin). */
  async listSchedules(signal?: AbortSignal): Promise<ScheduleListResponse> {
    return json(this.baseUrl, "GET", "/v1/schedules", { signal });
  },
} satisfies ThisType<HubClient>;
