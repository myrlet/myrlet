/**
 * React-free projections for the Task Detail panel: the root-to-current
 * ancestry resolved against the bounded tree read.
 *
 * Kept apart from the views so it can be unit-tested without a DOM. It never
 * invents a relationship and never mutates the records it reads.
 */

import type { TaskRecord, TaskTreeResponse } from "../../api/types";

/** Ancestry is display context; stop rather than walk an unbounded chain. */
export const MAX_ANCESTRY_LENGTH = 12;

/**
 * Root-to-current ancestry resolved against the bounded tree read.
 *
 * A parent missing from the read (truncated or out of range) ends the chain, so
 * the breadcrumb states only relationships the Hub actually returned. Parent
 * cycles are cut by the `seen` guard and the length bound.
 */
export function buildAncestry(
  task: TaskRecord,
  tree: TaskTreeResponse | null,
): TaskRecord[] {
  if (tree === null || tree.tasks.length === 0) {
    return [task];
  }
  const byId = new Map<string, TaskRecord>();
  for (const candidate of tree.tasks) {
    byId.set(candidate.id, candidate);
  }
  const chain: TaskRecord[] = [byId.get(task.id) ?? task];
  const seen = new Set<string>([chain[0].id]);
  let current = chain[0];

  while (current.task.parentTaskId !== null && chain.length < MAX_ANCESTRY_LENGTH) {
    const parent = byId.get(current.task.parentTaskId);
    if (!parent || seen.has(parent.id)) {
      break;
    }
    seen.add(parent.id);
    chain.unshift(parent);
    current = parent;
  }

  return chain;
}
