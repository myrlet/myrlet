/**
 * Session-scoped Activity view state (filter, search, expansion).
 *
 * Survives Inspector subtree remounts while one Hub session is live; released
 * when the session ends so a different Hub never inherits it.
 */

import type { ActivityFilter } from "../model/activityFilters";

export interface ActivityUiState {
  readonly filter: ActivityFilter;
  readonly query: string;
  readonly expanded: ReadonlySet<number>;
}

const activityUiCache = new Map<string, ActivityUiState>();

export function readActivityUi(taskId: string): ActivityUiState | undefined {
  return activityUiCache.get(taskId);
}

export function writeActivityUi(taskId: string, state: ActivityUiState): void {
  activityUiCache.set(taskId, state);
}

export function clearActivityUiCache(): void {
  activityUiCache.clear();
}
