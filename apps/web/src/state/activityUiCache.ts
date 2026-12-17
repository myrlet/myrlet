/**
 * Workspace-scoped Activity view state (filter, search, expansion, scroll position).
 *
 * The cache is an instance owned by the mounted Workspace: it survives workbench
 * subtree remounts within one Hub session, and it is released with the
 * Workspace when the session ends. There is deliberately no capacity policy
 * here — the Workspace lifecycle, not an LRU, bounds it.
 */

import type { ActivityFilter } from "../model/activityFilters";

/** A row survives reflow, while a pixel offset also covers controls and empty states. */
export type ActivityPosition = "end" | "top" | number | { seq: number; offset: number; top: number };

export interface ActivityUiState {
  readonly position?: ActivityPosition;
  /** Unsearched reading position for each filter, retained across tab switches. */
  readonly positions?: Partial<Record<ActivityFilter, ActivityPosition>>;
  readonly filter: ActivityFilter;
  readonly query: string;
  readonly expanded: ReadonlySet<number>;
  readonly openBySeq?: Map<number, boolean>;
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
