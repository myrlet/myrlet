/**
 * Workspace-scoped Activity view state (filter, search, expansion, scroll position).
 *
 * The cache is an instance owned by the mounted Workspace: it survives workbench
 * subtree remounts within one Hub session, and it is released with the
 * Workspace when the session ends. There is deliberately no capacity policy
 * here — the Workspace lifecycle, not an LRU, bounds it.
 */

import type { ActivityFilter } from "../model/activityFilters";

export interface ActivityUiState {
  readonly scrollTop?: number;
  readonly filter: ActivityFilter;
  readonly query: string;
  readonly expanded: ReadonlySet<number>;
}

export interface ActivityUiCache {
  read(taskId: string): ActivityUiState | undefined;
  write(taskId: string, state: ActivityUiState): void;
}

/** Create one Workspace's cache. The owner releases it by dropping the instance. */
export function createActivityUiCache(): ActivityUiCache {
  const states = new Map<string, ActivityUiState>();
  return {
    read: (taskId) => states.get(taskId),
    write: (taskId, state) => {
      states.set(taskId, state);
    },
  };
}
