/**
 * Pure dependency-relation helpers for 1:1 Task views (Flow, Board, By Worker).
 *
 * Computes upstream/downstream hover sets and topologically staged active
 * pipelines without inferring any facts beyond Hub-reported `dependencies`
 * and `blockedBy`.
 */

import type { SnapshotTaskSummary } from "../api/types";
import { isTaskTerminal } from "./taskState";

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

export interface PipelineLane {
  readonly id: string;
  /** Ordered left-to-right columns of Tasks (stage 0 = upstream roots). */
  readonly stages: readonly (readonly SnapshotTaskSummary[])[];
  readonly total: number;
}

export interface FlowPartition {
  readonly pipelines: readonly PipelineLane[];
  readonly standalone: readonly SnapshotTaskSummary[];
  readonly terminal: readonly SnapshotTaskSummary[];
}

const STATUS_PRIORITY: Readonly<Record<string, number>> = {
  running: 0,
  starting: 1,
  closing: 2,
  idle: 3,
  queued: 4,
  held: 5,
  draft: 6,
  active: 2,
  pending: 5,
  finished: 8,
  cancelled: 9,
};

function compareByUrgency(a: SnapshotTaskSummary, b: SnapshotTaskSummary): number {
  const pa = STATUS_PRIORITY[a.status] ?? 7;
  const pb = STATUS_PRIORITY[b.status] ?? 7;
  if (pa !== pb) return pa - pb;
  return b.updatedAtMs - a.updatedAtMs;
}

/**
 * Partition tasks into 1:1 left-to-right active dependency pipelines,
 * independent active tasks, and terminal tasks.
 */
export function partitionFlowTasks(tasks: readonly SnapshotTaskSummary[]): FlowPartition {
  const active: SnapshotTaskSummary[] = [];
  const terminal: SnapshotTaskSummary[] = [];
  for (const t of tasks) {
    if (t.kind === "execution" && isTaskTerminal(t)) terminal.push(t);
    else active.push(t);
  }
  terminal.sort((a, b) => b.updatedAtMs - a.updatedAtMs);

  const activeById = new Map(active.map((t) => [t.id, t] as const));
  const undirected = new Map<string, Set<string>>();
  const depsOf = new Map<string, Set<string>>();

  for (const t of active) {
    undirected.set(t.id, new Set());
    depsOf.set(t.id, new Set());
  }
  for (const t of active) {
    const depIds = new Set<string>();
    for (const d of t.dependencies) if (activeById.has(d.taskId)) depIds.add(d.taskId);
    for (const b of t.blockedBy) if (activeById.has(b.taskId)) depIds.add(b.taskId);
    if (t.parentTaskId && activeById.has(t.parentTaskId)) depIds.add(t.parentTaskId);
    for (const depId of depIds) {
      depsOf.get(t.id)!.add(depId);
      undirected.get(t.id)!.add(depId);
      undirected.get(depId)!.add(t.id);
    }
  }

  const visited = new Set<string>();
  const pipelines: PipelineLane[] = [];
  const standalone: SnapshotTaskSummary[] = [];

  for (const t of active) {
    if (visited.has(t.id)) continue;
    const comp: SnapshotTaskSummary[] = [];
    const queue = [t.id];
    visited.add(t.id);
    while (queue.length > 0) {
      const cur = queue.shift()!;
      const task = activeById.get(cur);
      if (task) comp.push(task);
      for (const next of undirected.get(cur) ?? []) {
        if (!visited.has(next)) {
          visited.add(next);
          queue.push(next);
        }
      }
    }

    if (comp.length < 2) {
      standalone.push(...comp);
      continue;
    }

    // Assign longest-path stage depth (bounded to avoid any pathological cycle).
    const depth = new Map<string, number>();
    const calcDepth = (id: string, stack: Set<string>): number => {
      const cached = depth.get(id);
      if (cached !== undefined) return cached;
      if (stack.has(id)) return 0;
      stack.add(id);
      let maxPrev = -1;
      for (const depId of depsOf.get(id) ?? []) {
        maxPrev = Math.max(maxPrev, calcDepth(depId, stack));
      }
      stack.delete(id);
      const d = maxPrev + 1;
      depth.set(id, d);
      return d;
    };

    const stageMap = new Map<number, SnapshotTaskSummary[]>();
    for (const item of comp) {
      const d = calcDepth(item.id, new Set());
      const bucket = stageMap.get(d) ?? [];
      bucket.push(item);
      stageMap.set(d, bucket);
    }
    const stages = Array.from(stageMap.entries())
      .sort(([a], [b]) => a - b)
      .map(([, list]) => list.sort(compareByUrgency));

    pipelines.push({
      id: stages[0]?.[0]?.id ?? comp[0].id,
      stages,
      total: comp.length,
    });
  }

  pipelines.sort((a, b) => b.total - a.total || compareByUrgency(a.stages[0][0], b.stages[0][0]));
  standalone.sort(compareByUrgency);

  return { pipelines, standalone, terminal };
}
