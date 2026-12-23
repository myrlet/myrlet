/**
 * Activity event routing for the Task Inspector.
 *
 * Hub SSE frames are invalidation hints, never state. `useHub` keeps its
 * debounced Snapshot refresh for every surface that needs it; Activity has a
 * narrower path so a timeline reacts to its own Task without polling and
 * without re-reading on unrelated news.
 *
 * The routing rule lives here as a pure function so it is testable in
 * isolation, and so no React state leaks into the wire-shape handling.
 */

import type { HubEventEnvelope } from "../api/types";

/**
 * The Task ID an event envelope names, or `null` when the payload carries no
 * usable ID. The payload is read for `taskId` alone rather than trusted as
 * state.
 */
export function eventTaskId(envelope: HubEventEnvelope): string | null {
  const payload = envelope.payload;
  if (typeof payload !== "object" || payload === null) {
    return null;
  }
  const taskId = (payload as { taskId?: unknown }).taskId;
  if (typeof taskId === "string" && taskId !== "") {
    return taskId;
  }
  // Unified notification payloads carry only the pointer in `data.task_id`.
  const data = (payload as { data?: unknown }).data;
  if (typeof data !== "object" || data === null) {
    return null;
  }
  const nested = (data as { task_id?: unknown }).task_id;
  return typeof nested === "string" && nested !== "" ? nested : null;
}

/**
 * The Task ID an event envelope names for Activity, or `null` when the frame is
 * unrelated. Only `task.activity` carries an Activity invalidation today.
 */
export function activityTaskId(envelope: HubEventEnvelope): string | null {
  if (envelope.kind !== "task.activity") {
    return null;
  }
  return eventTaskId(envelope);
}
