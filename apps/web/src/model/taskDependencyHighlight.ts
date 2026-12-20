/**
 * Pure dependency-relation helpers for 1:1 Task views (Flow, Board, By Worker).
 *
 * Computes upstream/downstream hover sets without inferring any facts beyond
 * Hub-reported `dependencies` and `blockedBy`.
 */

import type { SnapshotTaskSummary } from "../api/types";

export interface DependencyPeers {
  readonly upstream: ReadonlySet<string>;
  readonly downstream: ReadonlySet<string>;
}

const EMPTY_SET: ReadonlySet<string> = new Set();

export function dependencyPeersOf(
  hoveredId: string | null,
  tasks: readonly SnapshotTaskSummary[],
): DependencyPeers {
  if (!hoveredId) return { upstream: EMPTY_SET, downstream: EMPTY_SET };
  const parents = new Map<string, Set<string>>(), children = new Map<string, Set<string>>();
  for (const t of tasks) {
    const ids = new Set([...t.dependencies, ...t.blockedBy].map(d => d.taskId));
    if (t.parentTaskId) ids.add(t.parentTaskId);
    parents.set(t.id, ids);
    for (const id of ids) {
      if (!children.has(id)) children.set(id, new Set());
      children.get(id)!.add(t.id);
    }
  }
  function walk(edges: Map<string, Set<string>>) {
    const visited = new Set([hoveredId!]);
    for (const id of visited) for (const next of edges.get(id) ?? []) visited.add(next);
    visited.delete(hoveredId!);
    return visited;
  }
  return { upstream: walk(parents), downstream: walk(children) };
}

export function cardRelationState(
  taskId: string,
  hoveredId: string | null,
  peers: DependencyPeers,
): "self" | "upstream" | "downstream" | "dimmed" | undefined {
  if (!hoveredId) return undefined;
  if (peers.upstream.size === 0 && peers.downstream.size === 0) return undefined;
  if (taskId === hoveredId) return "self";
  if (peers.upstream.has(taskId)) return "upstream";
  if (peers.downstream.has(taskId)) return "downstream";
  return "dimmed";
}
