import type { SnapshotTaskSummary } from "../api/types";
import { compareTasks } from "./taskIndex";

/** Only direct recorded edges affect dependency rank. Shared roots affect grouping alone. */
export function visitTaskSources(task: SnapshotTaskSummary, link: (from: string, to: string) => void) {
  if (task.parentTaskId !== null) link(task.parentTaskId, task.id);
  if (task.sourceTaskId !== null) link(task.sourceTaskId, task.id);
  for (const dependency of task.dependencies) link(dependency.taskId, task.id);
}

/**
 * Connect Tasks that share one of the three recorded relations, plus siblings
 * that share a Root Task which is itself loaded. The latter keeps a loaded tree
 * framed even when an intermediate parent is outside the bounded Snapshot.
 */
function relationAdjacency(tasks: readonly SnapshotTaskSummary[]): Map<string, Set<string>> {
  const ids = new Set(tasks.map((task) => task.id));
  const adjacency = new Map<string, Set<string>>();
  const link = (from: string, to: string): void => {
    if (from === to || !ids.has(from) || !ids.has(to)) return;
    let forward = adjacency.get(from);
    if (forward === undefined) {
      forward = new Set<string>();
      adjacency.set(from, forward);
    }
    forward.add(to);
    let backward = adjacency.get(to);
    if (backward === undefined) {
      backward = new Set<string>();
      adjacency.set(to, backward);
    }
    backward.add(from);
  };

  for (const task of tasks) {
    visitTaskSources(task, link);
    if (task.rootTaskId !== task.id) link(task.rootTaskId, task.id);
  }
  return adjacency;
}

/** Split the loaded set into connected relation components, in display order. */
export function relationComponents(tasks: readonly SnapshotTaskSummary[]): SnapshotTaskSummary[][] {
  const ordered = [...tasks].sort(compareTasks);
  const byId = new Map(ordered.map((task) => [task.id, task]));
  const adjacency = relationAdjacency(ordered);
  const seen = new Set<string>();
  const components: SnapshotTaskSummary[][] = [];

  for (const task of ordered) {
    if (seen.has(task.id)) continue;
    seen.add(task.id);
    const members: SnapshotTaskSummary[] = [];
    const pending = [task.id];
    while (pending.length > 0) {
      const id = pending.pop() as string;
      const member = byId.get(id);
      if (member !== undefined) members.push(member);
      for (const neighbour of adjacency.get(id) ?? []) {
        if (!seen.has(neighbour)) {
          seen.add(neighbour);
          pending.push(neighbour);
        }
      }
    }
    components.push(members.sort(compareTasks));
  }
  return components;
}

interface RelationColumns {
  /** Columns ordered upstream-first, each ordered for readable edge routing. */
  readonly columns: readonly (readonly SnapshotTaskSummary[])[];
}

/**
 * Longest-path layering over the component's real relations. A dependency or
 * parent always lands in a later column than its source, so every intra-group
 * edge runs between adjacent columns instead of crossing arbitrary rows.
 */
export function relationColumns(members: readonly SnapshotTaskSummary[]): RelationColumns {
  const byId = new Map(members.map((task) => [task.id, task]));
  const predecessors = new Map<string, Set<string>>();
  const successors = new Map<string, Set<string>>();
  const link = (from: string, to: string): void => {
    if (from === to || !byId.has(from) || !byId.has(to)) return;
    let sources = predecessors.get(to);
    if (sources === undefined) {
      sources = new Set<string>();
      predecessors.set(to, sources);
    }
    if (sources.has(from)) return;
    sources.add(from);
    let targets = successors.get(from);
    if (targets === undefined) {
      targets = new Set<string>();
      successors.set(from, targets);
    }
    targets.add(to);
  };

  for (const task of members) {
    visitTaskSources(task, link);
  }

  const rank = new Map<string, number>(members.map((task) => [task.id, 0]));
  const indegree = new Map<string, number>(members.map((task) => [task.id, predecessors.get(task.id)?.size ?? 0]));
  const settled = new Set<string>();
  const ready = members.filter((task) => (indegree.get(task.id) ?? 0) === 0).map((task) => task.id);
  // Input and adjacency insertion order are deterministic. Visit the queue in O(V+E).
  for (let cursor = 0; cursor < ready.length; cursor++) {
    const id = ready[cursor];
    settled.add(id);
    for (const next of successors.get(id) ?? []) {
      rank.set(next, Math.max(rank.get(next) ?? 0, (rank.get(id) ?? 0) + 1));
      const remaining = (indegree.get(next) ?? 0) - 1;
      indegree.set(next, remaining);
      if (remaining === 0) ready.push(next);
    }
  }

  /* A recorded cycle still lays out: its members follow the settled frontier
     in creation order rather than collapsing onto one another. */
  if (settled.size < members.length) {
    let frontier = Math.max(0, ...rank.values());
    for (const task of [...members].sort(compareTasks)) {
      if (!settled.has(task.id)) {
        frontier += 1;
        rank.set(task.id, frontier);
      }
    }
  }

  const grouped = new Map<number, SnapshotTaskSummary[]>();
  for (const task of members) {
    const column = rank.get(task.id) ?? 0;
    const bucket = grouped.get(column);
    if (bucket) bucket.push(task);
    else grouped.set(column, [task]);
  }

  /* Within a column, keep children near their parents and dependents near
     their sources; creation time stays the deterministic tie-break. */
  const normalizedIndex = new Map<string, number>();
  const columns: SnapshotTaskSummary[][] = [];
  const columnCount = Math.max(0, ...grouped.keys()) + 1;
  for (let column = 0; column < columnCount; column += 1) {
    const layer = grouped.get(column) ?? [];
    layer.sort((a, b) => {
      const centre = (task: SnapshotTaskSummary): number => {
        const values = [...(predecessors.get(task.id) ?? [])]
          .map((id) => normalizedIndex.get(id))
          .filter((value): value is number => value !== undefined);
        if (values.length === 0) return 0;
        return values.reduce((sum, value) => sum + value, 0) / values.length;
      };
      return centre(a) - centre(b) || compareTasks(a, b);
    });
    layer.forEach((task, index) => {
      normalizedIndex.set(task.id, layer.length > 1 ? index / (layer.length - 1) : 0);
    });
    columns.push(layer);
  }
  return { columns };
}
