/**
 * Work Atlas — shared canvas geometry and edge routing.
 *
 * Pure functions: the same positions always produce the same edges and the
 * same camera frame. Edges are limited to the three relationships Hub records:
 * parent, dependencies, and source.
 */

import type { SnapshotTaskSummary, TaskStatus } from "../api/types";
import { isTaskTerminal } from "../model/taskState";

export const NODE_WIDTH = 320;
/** Shared height for active and staging cards. */
export const NODE_HEIGHT = 192;
/** Reserve the reference row even when a stale claim has both progress and usage. */
export const RUNNING_HEIGHT = 160;
export const FINISHED_HEIGHT = 104;
export const NODE_HEIGHT_COMPACT = 176;

/** Morphological status-driven fixed card height on the Topology canvas. */
export function nodeHeightFor(status: TaskStatus): number {
  if (status === "running") return RUNNING_HEIGHT;
  if (status === "finished") return FINISHED_HEIGHT;
  return isTaskTerminal({ status }) ? NODE_HEIGHT_COMPACT : NODE_HEIGHT;
}

export type AtlasEdgeKind = "parent" | "dependency" | "source";

export interface AtlasPosition { x: number; y: number; }

export interface AtlasNode { task: SnapshotTaskSummary; x: number; y: number; }

/** One Root Task and the world-space block its tree occupies. */
export interface AtlasTreeAnchor {
  rootId: string;
  x: number;
  y: number;
}

export interface AtlasLayout {
  nodes: AtlasNode[];
  width: number;
  height: number;
}

export interface AtlasEdge {
  key: string;
  kind: AtlasEdgeKind;
  sourceId: string;
  targetId: string;
  sourceStatus: TaskStatus;
  targetStatus: TaskStatus;
  path: string;
  labelX: number;
  labelY: number;
  /** World-space endpoint of the routed curve (card edge, not card center). */
  sourceX: number;
  sourceY: number;
  targetX: number;
  targetY: number;
}

const round = (value: number): number => Math.round(value * 100) / 100;

/* --------------------------------------------------------------------- */
/* Viewport framing                                                       */
/* --------------------------------------------------------------------- */

/** Canvas transform: world point `p` lands at `pan + p * scale` in stage space. */
export interface AtlasView { panX: number; panY: number; scale: number; }

export interface AtlasFramingBounds { minX: number; minY: number; width: number; height: number; }

interface RoutedEdge {
  path: string;
  labelX: number;
  labelY: number;
  sourceX: number;
  sourceY: number;
  targetX: number;
  targetY: number;
}

function cubicRoute(
  start: AtlasPosition,
  controlA: AtlasPosition,
  controlB: AtlasPosition,
  end: AtlasPosition,
): RoutedEdge {
  const path =
    `M ${round(start.x)} ${round(start.y)} ` +
    `C ${round(controlA.x)} ${round(controlA.y)}, ` +
    `${round(controlB.x)} ${round(controlB.y)}, ${round(end.x)} ${round(end.y)}`;
  return {
    path,
    labelX: round((start.x + 3 * controlA.x + 3 * controlB.x + end.x) / 8),
    labelY: round((start.y + 3 * controlA.y + 3 * controlB.y + end.y) / 8),
    sourceX: round(start.x),
    sourceY: round(start.y),
    targetX: round(end.x),
    targetY: round(end.y),
  };
}


/**
 * Horizontal neighbours connect right → left; adjacent same-column cards
 * connect bottom → top; non-adjacent same-column cards (with intermediate
 * cards between them) route through a right-side gutter channel so curves
 * never slice across intervening card text.
 */
function routeEdge(
  source: AtlasPosition,
  target: AtlasPosition,
  sourceHeight: number,
  targetHeight: number,
  gutterLane: number | null,
  cardWidth: number,
  port: number,
): RoutedEdge {
  if (Math.abs(source.x - target.x) < 40) {
    if (target.y > source.y && gutterLane === null) {
      const start = { x: source.x + cardWidth / 2, y: source.y + sourceHeight + 5 };
      const end = { x: target.x + cardWidth / 2 + port, y: target.y - 5 };
      const lift = Math.max(24, (end.y - start.y) / 2);
      return cubicRoute(start, { x: start.x, y: start.y + lift }, { x: end.x, y: end.y - lift }, end);
    }
    const lane = gutterLane ?? 0;
    const start = { x: source.x + cardWidth + 5, y: source.y + sourceHeight / 2 };
    const end = { x: target.x + cardWidth + 5, y: target.y + targetHeight / 2 + port };
    const bulge = Math.max(36, Math.min(92, 34 + lane * 14 + Math.abs(end.y - start.y) * 0.08));
    return cubicRoute(start, { x: start.x + bulge, y: start.y }, { x: end.x + bulge, y: end.y }, end);
  }

  const forward = target.x > source.x;
  const start = { x: forward ? source.x + cardWidth + 5 : source.x - 5, y: source.y + sourceHeight / 2 };
  const end = { x: forward ? target.x - 5 : target.x + cardWidth + 5, y: target.y + targetHeight / 2 + port };
  const reach = Math.max(48, Math.abs(end.x - start.x) * 0.45);
  return cubicRoute(
    start,
    { x: start.x + (forward ? reach : -reach), y: start.y },
    { x: end.x - (forward ? reach : -reach), y: end.y },
    end,
  );
}

const EDGE_ORDER: Readonly<Record<AtlasEdgeKind, number>> = { source: 0, dependency: 1, parent: 2 };

export interface ComputeAtlasEdgesOptions {
  readonly cardWidth?: number;
  readonly heightFor?: (status: TaskStatus) => number;
}

/** Real relationship edges only: both endpoints visible and the relation recorded. */
export function computeAtlasEdges(
  tasks: readonly SnapshotTaskSummary[],
  positions: ReadonlyMap<string, AtlasPosition>,
  options?: ComputeAtlasEdgesOptions,
): AtlasEdge[] {
  const cardWidth = options?.cardWidth ?? NODE_WIDTH;
  // Heights depend only on status within one layout. Routing scans the same
  // obstacles across many edges; resolve each encountered height just once.
  const heights: Partial<Record<TaskStatus, number>> = {};
  const heightFor = (status: TaskStatus) => heights[status] ??= (options?.heightFor ?? nodeHeightFor)(status);
  const edges: AtlasEdge[] = [];
  const seen = new Set<string>();
  const statusById = new Map<string, TaskStatus>();
  for (const task of tasks) {
    statusById.set(task.id, task.status);
  }

  // Build once, only for routes that need obstacles. Even positions without
  // a visible task occupy space. Their fallback height is the standard card.
  let obstacles: (AtlasPosition & { id: string; bottom: number })[] | undefined;
  let maxHeight = 0;
  function cardsByTop() {
    if (!obstacles) {
      obstacles = [];
      for (const [id, { x, y }] of positions) {
        const status = statusById.get(id);
        const height = status ? heightFor(status) : NODE_HEIGHT;
        maxHeight = Math.max(maxHeight, height);
        obstacles.push({ id, x, y, bottom: y + height });
      }
      obstacles.sort((a, b) => a.y - b.y);
    }
    return obstacles;
  }

  function lastCardAbove(y: number) {
    const cards = cardsByTop();
    let low = 0, high = cards.length;
    while (low < high) {
      const mid = Math.floor((low + high) / 2);
      if (cards[mid].y < y) low = mid + 1;
      else high = mid;
    }
    return low - 1;
  }

  const hasInterveningCard = (
    sourceId: string,
    targetId: string,
    source: AtlasPosition,
    sourceHeight: number,
    target: AtlasPosition,
  ): boolean => {
    const top = source.y + sourceHeight + 4;
    const bottom = target.y - 5;
    if (bottom <= top) return false;
    const cards = cardsByTop();
    for (let i = lastCardAbove(bottom); i >= 0; i--) {
      const card = cards[i];
      if (card.y + maxHeight <= top) break;
      if (card.id === sourceId || card.id === targetId) continue;
      if (Math.abs(card.x - source.x) < cardWidth * 0.8 && card.bottom > top) return true;
    }
    return false;
  };

  // Cross-column dependencies between adjacent rows can follow their shared
  // gutter, including when another card in the upper row is taller.
  function rowGutter(source: AtlasPosition, target: AtlasPosition, sourceHeight: number, targetHeight: number, port: number): RoutedEdge | null {
    if (Math.abs(source.x - target.x) < cardWidth) return null;
    const down = source.y < target.y;
    const upper = down ? source : target;
    const lower = down ? target : source;
    const upperBottom = upper.y + (down ? sourceHeight : targetHeight);
    if (upperBottom >= lower.y) return null;

    const sourceX = source.x + cardWidth / 2;
    const targetX = target.x + cardWidth / 2 + port;
    const left = Math.min(sourceX, targetX);
    const right = Math.max(sourceX, targetX);
    let ceiling = upperBottom;
    const cards = cardsByTop();
    for (let i = lastCardAbove(lower.y); i >= 0; i--) {
      const card = cards[i];
      if (card.y <= upper.y && card.y + maxHeight <= ceiling) break;
      if (card.x >= right || card.x + cardWidth <= left) continue;
      // An intervening row or manually offset card interrupts this corridor.
      if (card.y > upper.y) return null;
      ceiling = Math.max(ceiling, card.bottom);
    }
    if (ceiling >= lower.y) return null;
    const sourceY = down ? upperBottom + 5 : lower.y - 5;
    const targetY = down ? lower.y - 5 : upperBottom + 5;
    const labelY = round((ceiling + lower.y) / 2);
    // Leave a short straight approach so the arrow points at the card edge.
    const radius = Math.min(8, Math.abs(labelY - sourceY) / 2, Math.abs(targetY - labelY) / 2);
    const dx = Math.sign(targetX - sourceX) * radius;
    const dy = (down ? 1 : -1) * radius;
    const path = `M ${sourceX} ${sourceY} V ${labelY - dy} Q ${sourceX} ${labelY} ${sourceX + dx} ${labelY} ` +
      `H ${targetX - dx} Q ${targetX} ${labelY} ${targetX} ${labelY + dy} V ${targetY}`;
    return { path, labelX: (sourceX + targetX) / 2, labelY, sourceX, sourceY, targetX, targetY };
  }

  // A link that skips a lane needs a clear horizontal corridor between
  // cards. Use the nearest open row gap, then turn in the two side gutters.
  function crossLane(source: AtlasPosition, target: AtlasPosition, sourceHeight: number, targetHeight: number, port: number): RoutedEdge | null {
    if (target.x - source.x < 2 * cardWidth) return null;
    const sourceX = source.x + cardWidth + 5;
    const targetX = target.x - 5;
    const sourceY = source.y + sourceHeight / 2;
    const targetY = target.y + targetHeight / 2 + port;
    const cards = cardsByTop();
    const crosses = (x: number) => x < targetX && x + cardWidth > sourceX;
    let found = false;
    let above = sourceY;
    let below = sourceY;
    for (const card of cards) {
      if (!crosses(card.x)) continue;
      found = true;
      if (card.y - 10 >= below) break;
      if (below < card.bottom + 10) below = card.bottom + 10;
    }
    if (!found) return null;
    for (let i = cards.length - 1; i >= 0; i--) {
      const card = cards[i];
      if (card.y + maxHeight + 10 <= above) break;
      if (crosses(card.x) && card.y - 10 < above && above < card.bottom + 10) above = card.y - 10;
    }
    const y = Math.abs(targetY - above) < Math.abs(targetY - below) ? above : below;
    const x1 = sourceX + 26;
    const x2 = targetX - 26;
    const start = Math.sign(y - sourceY) * Math.min(10, Math.abs(y - sourceY) / 2);
    const end = Math.sign(targetY - y) * Math.min(10, Math.abs(targetY - y) / 2);
    const path = `M ${sourceX} ${sourceY} H ${x1 - 10} Q ${x1} ${sourceY} ${x1} ${sourceY + start} ` +
      `V ${y - start} Q ${x1} ${y} ${x1 + 10} ${y} H ${x2 - 10} Q ${x2} ${y} ${x2} ${y + end} ` +
      `V ${targetY - end} Q ${x2} ${targetY} ${x2 + 10} ${targetY} H ${targetX}`;
    return { path, sourceX, sourceY, targetX, targetY, labelX: (x1 + x2) / 2, labelY: y };
  }

  let gutterCount = 0;
  const ports = new Map<string, { edge: AtlasEdge; route: (port: number) => RoutedEdge }[]>();

  const add = (kind: AtlasEdgeKind, sourceId: string, targetId: string): void => {
    if (sourceId === targetId) {
      return;
    }
    const key = `${kind}:${sourceId}->${targetId}`;
    const source = positions.get(sourceId);
    const target = positions.get(targetId);
    const sourceStatus = statusById.get(sourceId);
    const targetStatus = statusById.get(targetId);
    if (seen.has(key) || !source || !target || !sourceStatus || !targetStatus) {
      return;
    }
    seen.add(key);
    const sourceHeight = heightFor(sourceStatus);
    const targetHeight = heightFor(targetStatus);
    const needsGutter =
      Math.abs(source.x - target.x) < 40 &&
      (target.y <= source.y || hasInterveningCard(sourceId, targetId, source, sourceHeight, target));
    const gutterLane = needsGutter ? gutterCount++ : null;
    const route = (port: number) =>
      (kind === "dependency" ? rowGutter(source, target, sourceHeight, targetHeight, port) : null)
      ?? crossLane(source, target, sourceHeight, targetHeight, port)
      ?? routeEdge(source, target, sourceHeight, targetHeight, gutterLane, cardWidth, port);
    const edge = { key, kind, sourceId, targetId, sourceStatus, targetStatus, ...route(0) };
    edges.push(edge);
    const endpoint = `${edge.targetX},${edge.targetY}`;
    const group = ports.get(endpoint) ?? [];
    group.push({ edge, route });
    ports.set(endpoint, group);
  };

  for (const task of tasks) {
    const position = positions.get(task.id);
    if (!position) continue;
    ports.clear();
    if (task.parentTaskId !== null) {
      add("parent", task.parentTaskId, task.id);
    }
    if (task.sourceTaskId !== null) {
      add("source", task.sourceTaskId, task.id);
    }
    for (const dependency of task.dependencies) {
      add("dependency", dependency.taskId, task.id);
    }
    // Split coincident approaches symmetrically, ordered by the source on
    // that axis. Crowded sides keep the shared, emphasis-aware arrowhead.
    for (const group of ports.values()) {
      if (group.length < 2) continue;
      const first = group[0].edge;
      const vertical = Math.abs(first.targetX - position.x - cardWidth / 2) < 1;
      const span = vertical ? cardWidth : heightFor(task.status);
      const step = Math.min(32, (span - 40) / (group.length - 1));
      if (step < 24) continue;
      const axis = vertical ? "sourceX" : "sourceY";
      group.sort((a, b) => a.edge[axis] - b.edge[axis]);
      group.forEach(({ edge, route }, i) => Object.assign(edge, route((i - (group.length - 1) / 2) * step)));
    }
  }

  edges.sort((a, b) => EDGE_ORDER[a.kind] - EDGE_ORDER[b.kind]);
  return edges;
}

/** Everything a focused Task shows on the canvas. */
export interface AtlasSubgraph {
  nodeIds: Set<string>;
  edgeKeys: Set<string>;
}

/**
 * Full relationship path through `focusId`: every upstream ancestor, every
 * downstream descendant, transitive dependencies and immediate retry lineage.
 */
export function computeConnectedSubgraph(
  focusId: string,
  edges: readonly AtlasEdge[],
): AtlasSubgraph {
  const nodeIds = new Set<string>([focusId]);
  const edgeKeys = new Set<string>();

  const parentOf = new Map<string, AtlasEdge>();
  const childrenOf = new Map<string, AtlasEdge[]>();
  for (const edge of edges) {
    if (edge.kind !== "parent") continue;
    if (!parentOf.has(edge.targetId)) parentOf.set(edge.targetId, edge);
    const children = childrenOf.get(edge.sourceId);
    if (children) children.push(edge);
    else childrenOf.set(edge.sourceId, [edge]);
  }

  // Upward: the ancestry spine, one Parent edge per hop.
  let ancestorId = focusId;
  const visitedAncestors = new Set<string>([focusId]);
  for (;;) {
    const edge = parentOf.get(ancestorId);
    if (!edge || visitedAncestors.has(edge.sourceId)) break;
    visitedAncestors.add(edge.sourceId);
    nodeIds.add(edge.sourceId);
    edgeKeys.add(edge.key);
    ancestorId = edge.sourceId;
  }

  // Downward: every descendant subtree, breadth-first over Parent edges.
  const visitedDescendants = new Set<string>([focusId]);
  for (const current of visitedDescendants) {
    for (const edge of childrenOf.get(current) ?? []) {
      if (visitedDescendants.has(edge.targetId)) continue;
      visitedDescendants.add(edge.targetId);
      nodeIds.add(edge.targetId);
      edgeKeys.add(edge.key);
    }
  }

  for (const edge of edges) if (edge.kind === "source" && (edge.sourceId === focusId || edge.targetId === focusId)) {
    nodeIds.add(edge.sourceId);
    nodeIds.add(edge.targetId);
    edgeKeys.add(edge.key);
  }
  // Walk prerequisites and dependents separately. A shared prerequisite does not make siblings descendants.
  for (const direction of ["sourceId", "targetId"] as const) {
    const adjacent = new Map<string, AtlasEdge[]>();
    for (const edge of edges) {
      if (edge.kind !== "dependency") continue;
      const list = adjacent.get(edge[direction]) ?? [];
      list.push(edge);
      adjacent.set(edge[direction], list);
    }
    const visited = new Set([focusId]);
    for (const id of visited) for (const edge of adjacent.get(id) ?? []) {
      const next = direction === "sourceId" ? edge.targetId : edge.sourceId;
      visited.add(next);
      nodeIds.add(next);
      edgeKeys.add(edge.key);
    }
  }

  return { nodeIds, edgeKeys };
}
