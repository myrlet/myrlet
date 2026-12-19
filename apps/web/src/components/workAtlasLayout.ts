/**
 * Work Atlas — shared canvas geometry and edge routing.
 *
 * Pure functions: the same positions always produce the same edges and the
 * same camera frame. Edges are limited to the three relationships Hub records:
 * parent, dependencies, and source.
 */

import type { SnapshotTaskSummary, TaskState } from "../api/types";
import { isTaskTerminal, taskStateOf } from "../model/taskState";

export const NODE_WIDTH = 320;
/** Shared height for active and staging cards. */
export const NODE_HEIGHT = 192;
/** Finished executions only need a two-line title and references. */
export const FINISHED_HEIGHT = 104;
export const NODE_HEIGHT_COMPACT = 176;
/** Cancelled cards retain their reason. */
export const NODE_HEIGHT_CANCELLED = NODE_HEIGHT_COMPACT;

/** Morphological status-driven fixed card height on the Topology canvas. */
export function nodeHeightFor(state: TaskState): number {
  if (state.kind === "execution" && state.status === "finished") return FINISHED_HEIGHT;
  if (state.kind === "execution" && state.status === "cancelled") return NODE_HEIGHT_CANCELLED;
  return isTaskTerminal(state) ? NODE_HEIGHT_COMPACT : NODE_HEIGHT;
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
  sourceState: TaskState;
  targetState: TaskState;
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

export interface AtlasFramingOptions {
  minScale: number;
  maxScale: number;
  padX: number;
  padTop: number;
  /** Bottom inset; the overview map and the zoom cluster live here. */
  padBottom: number;
  /** Left inset beyond `padX`, added to the overview map's own width. */
  padLeft?: number;
}

export interface AtlasComfortOptions {
  /** Fit scales under this read as unreadable cards, so the first frame stays crisp. */
  minScale: number;
  maxScale: number;
  pad: number;
  /** Extra insets for the overlays that sit above the canvas. */
  padding?: { top?: number; right?: number; bottom?: number; left?: number };
}

/** Whole-atlas frame; `zoomToFit` is the same scale so callers can compare it. */
export function fitAtlasFrame(
  width: number,
  height: number,
  bounds: AtlasFramingBounds,
  options: AtlasFramingOptions,
): { view: AtlasView; zoomToFit: number } {
  const padLeft = options.padX + (options.padLeft ?? 0);
  const availW = Math.max(120, width - padLeft - options.padX);
  const availH = Math.max(120, height - options.padTop - options.padBottom);
  const zoomToFit = Math.min(availW / bounds.width, availH / bounds.height);
  const scale = Math.min(options.maxScale, Math.max(options.minScale, zoomToFit));
  return {
    view: {
      scale,
      panX: padLeft + Math.max(0, (availW - bounds.width * scale) / 2) - bounds.minX * scale,
      panY: options.padTop + Math.max(0, (availH - bounds.height * scale) / 2) - bounds.minY * scale,
    },
    zoomToFit,
  };
}

/**
 * Readable first frame: anchor the atlas origin — never the atlas center — at a
 * comfortable inset, so cards stay crisp and keep their Delivery/Progress
 * footer. It never magnifies past the size that actually fills the stage, so a
 * tall board still starts with all of its cards on screen instead of a crisp
 * crop the operator has to `Fit` by hand.
 */
export function comfortableAtlasFrame(
  bounds: AtlasFramingBounds,
  zoomToFit: number,
  options: AtlasComfortOptions,
): AtlasView {
  const scale = Math.min(options.maxScale, Math.max(options.minScale, zoomToFit));
  const padLeft = options.pad + (options.padding?.left ?? 0);
  const padTop = options.pad + (options.padding?.top ?? 0);
  return { scale, panX: padLeft - bounds.minX * scale, panY: padTop - bounds.minY * scale };
}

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
  cardWidth: number = NODE_WIDTH,
): RoutedEdge {
  if (Math.abs(source.x - target.x) < 40) {
    if (target.y > source.y && gutterLane === null) {
      const start = { x: source.x + cardWidth / 2, y: source.y + sourceHeight + 5 };
      const end = { x: target.x + cardWidth / 2, y: target.y - 5 };
      const lift = Math.max(24, (end.y - start.y) / 2);
      return cubicRoute(start, { x: start.x, y: start.y + lift }, { x: end.x, y: end.y - lift }, end);
    }
    const lane = gutterLane ?? 0;
    const start = { x: source.x + cardWidth + 5, y: source.y + sourceHeight / 2 };
    const end = { x: target.x + cardWidth + 5, y: target.y + targetHeight / 2 };
    const bulge = Math.max(36, Math.min(92, 34 + lane * 14 + Math.abs(end.y - start.y) * 0.08));
    return cubicRoute(start, { x: start.x + bulge, y: start.y }, { x: end.x + bulge, y: end.y }, end);
  }

  const forward = target.x > source.x;
  const start = { x: forward ? source.x + cardWidth + 5 : source.x - 5, y: source.y + sourceHeight / 2 };
  const end = { x: forward ? target.x - 5 : target.x + cardWidth + 5, y: target.y + targetHeight / 2 };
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
  readonly heightFor?: (state: TaskState) => number;
}

/** Real relationship edges only: both endpoints visible and the relation recorded. */
export function computeAtlasEdges(
  tasks: readonly SnapshotTaskSummary[],
  positions: ReadonlyMap<string, AtlasPosition>,
  options?: ComputeAtlasEdgesOptions,
): AtlasEdge[] {
  const cardWidth = options?.cardWidth ?? NODE_WIDTH;
  const heightFor = options?.heightFor ?? nodeHeightFor;
  const edges: AtlasEdge[] = [];
  const seen = new Set<string>();
  const stateById = new Map<string, TaskState>();
  for (const task of tasks) {
    stateById.set(task.id, taskStateOf(task));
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
    for (const [id, pos] of positions) {
      if (id === sourceId || id === targetId) continue;
      if (Math.abs(pos.x - source.x) >= cardWidth * 0.8) continue;
      const state = stateById.get(id);
      const height = state ? heightFor(state) : NODE_HEIGHT;
      if (pos.y + height > top && pos.y < bottom) {
        return true;
      }
    }
    return false;
  };

  // Cross-column dependencies between adjacent rows can follow their shared
  // gutter, including when another card in the upper row is taller.
  function rowGutter(source: AtlasPosition, target: AtlasPosition, sourceHeight: number, targetHeight: number): RoutedEdge | null {
    if (Math.abs(source.x - target.x) < cardWidth) return null;
    const down = source.y < target.y;
    const upper = down ? source : target;
    const lower = down ? target : source;
    const upperBottom = upper.y + (down ? sourceHeight : targetHeight);
    if (upperBottom >= lower.y) return null;

    const sourceX = source.x + cardWidth / 2;
    const targetX = target.x + cardWidth / 2;
    const left = Math.min(sourceX, targetX);
    const right = Math.max(sourceX, targetX);
    let ceiling = upperBottom;
    for (const [id, pos] of positions) {
      if (pos.x >= right || pos.x + cardWidth <= left || pos.y >= lower.y) continue;
      // An intervening row or manually offset card interrupts this corridor.
      if (pos.y > upper.y) return null;
      const state = stateById.get(id);
      ceiling = Math.max(ceiling, pos.y + (state ? heightFor(state) : NODE_HEIGHT));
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
  function crossLane(source: AtlasPosition, target: AtlasPosition, sourceHeight: number, targetHeight: number): RoutedEdge | null {
    if (target.x - source.x < 2 * cardWidth) return null;
    const sourceX = source.x + cardWidth + 5;
    const targetX = target.x - 5;
    const sourceY = source.y + sourceHeight / 2;
    const targetY = target.y + targetHeight / 2;
    const obstacles: { top: number; bottom: number }[] = [];
    for (const [id, pos] of positions) {
      if (pos.x >= targetX || pos.x + cardWidth <= sourceX) continue;
      const state = stateById.get(id);
      obstacles.push({ top: pos.y - 10, bottom: pos.y + (state ? heightFor(state) : NODE_HEIGHT) + 10 });
    }
    if (!obstacles.length) return null;
    let above = sourceY;
    let below = sourceY;
    obstacles.sort((a, b) => a.top - b.top);
    for (const { top, bottom } of obstacles) {
      if (top < below && below < bottom) below = bottom;
    }
    for (let i = obstacles.length - 1; i >= 0; i--) {
      const { top, bottom } = obstacles[i];
      if (top < above && above < bottom) above = top;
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

  const add = (kind: AtlasEdgeKind, sourceId: string, targetId: string): void => {
    if (sourceId === targetId) {
      return;
    }
    const key = `${kind}:${sourceId}->${targetId}`;
    const source = positions.get(sourceId);
    const target = positions.get(targetId);
    const sourceState = stateById.get(sourceId);
    const targetState = stateById.get(targetId);
    if (seen.has(key) || !source || !target || !sourceState || !targetState) {
      return;
    }
    seen.add(key);
    const sourceHeight = heightFor(sourceState);
    const targetHeight = heightFor(targetState);
    const needsGutter =
      Math.abs(source.x - target.x) < 40 &&
      (target.y <= source.y || hasInterveningCard(sourceId, targetId, source, sourceHeight, target));
    const gutterLane = needsGutter ? gutterCount++ : null;
    edges.push({
      key,
      kind,
      sourceId,
      targetId,
      sourceState,
      targetState,
      ...((kind === "dependency" ? rowGutter(source, target, sourceHeight, targetHeight) : null)
        ?? crossLane(source, target, sourceHeight, targetHeight)
        ?? routeEdge(source, target, sourceHeight, targetHeight, gutterLane, cardWidth)),
    });
  };

  for (const task of tasks) {
    if (!positions.has(task.id)) {
      continue;
    }
    if (task.parentTaskId !== null) {
      add("parent", task.parentTaskId, task.id);
    }
    if (task.sourceTaskId !== null) {
      add("source", task.sourceTaskId, task.id);
    }
    for (const dependencyId of new Set(task.dependencies.map((dependency) => dependency.taskId))) {
      add("dependency", dependencyId, task.id);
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

  const parentEdges = edges.filter((edge) => edge.kind === "parent");
  const parentOf = new Map<string, AtlasEdge>();
  const childrenOf = new Map<string, AtlasEdge[]>();
  for (const edge of parentEdges) {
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
  const queue: string[] = [focusId];
  const visitedDescendants = new Set<string>([focusId]);
  while (queue.length > 0) {
    const current = queue.shift() as string;
    for (const edge of childrenOf.get(current) ?? []) {
      if (visitedDescendants.has(edge.targetId)) continue;
      visitedDescendants.add(edge.targetId);
      nodeIds.add(edge.targetId);
      edgeKeys.add(edge.key);
      queue.push(edge.targetId);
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
