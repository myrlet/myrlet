/**
 * Spatial canvas layout: relation groups plus independent tasks, deterministic.
 *
 * The canvas stops tiling every Task into one grid. Instead it separates the
 * loaded set by what a reader actually needs:
 *
 * - **Relation groups** (Zone 1): every connected component of the three Hub
 *   relations (parent, dependency, source) becomes a framed group. Members are
 *   ranked upstream-first so a dependency's source sits in the column to its
 *   left and its edge stays short and visible. Collapsing a group shrinks it to
 *   one summary card without moving any other zone.
 * - **Independent Tasks** (Zone 2): Tasks that own no relation inside the
 *   loaded set are laid out in a responsive grid beside Zone 1.
 *
 * Terminal tasks without relations are partitioned into History before layout.
 *
 * Pure functions only: the same Task list and collapse set always produce the
 * same positions.
 */

import type { SnapshotTaskSummary, TaskStatus } from "../api/types";
import { compareTasks } from "../model/taskIndex";
import { taskDisplayTitle } from "../model/taskDisplay";
import { NODE_WIDTH, computeAtlasEdges, nodeHeightFor } from "./workAtlasLayout";
import type { AtlasEdge, AtlasNode, AtlasPosition } from "./workAtlasLayout";

/** Gaps inside a group frame: header band, side padding, and inter-card spacing. */
export const GROUP_HEADER_HEIGHT = 44;
export const GROUP_PADDING = 16;
export const GROUP_GAP_X = 32;
export const GROUP_GAP_Y = 24;
export const ZONE_GAP_Y = 44;
export const STANDALONE_HEADER_HEIGHT = 38;
/** Gutter between standalone columns and rows. */
const STANDALONE_GAP_X = 14;
const STANDALONE_GAP_Y = 24;
/** Vertical gap between cards inside a relation column. */
const TREE_GAP_Y = 22;
/** Horizontal gap between relation columns (upstream → downstream). */
const TREE_GAP_X = 64;
/** Extra right-side gutter inside a group frame for cross-row dependency curves. */
const GROUP_DEP_GUTTER_RIGHT = 32;
/** Standalone cards per row: `1` is the single column a narrow stage falls back to. */
export const DEFAULT_STANDALONE_COLUMNS = 3;
export const MAX_STANDALONE_COLUMNS = 8;

/** Dashed container framing independent (relation-free) Tasks below the workflow zone. */
export interface StandaloneZone {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
  readonly count: number;
  readonly counts: Readonly<Record<TaskStatus, number>>;
}

/** One framed relation component on the canvas. */
export interface SpatialGroup {
  readonly rootId: string;
  readonly title: string;
  /** The group's upstream anchor, used for the title and collapsed summary. */
  readonly root: SnapshotTaskSummary;
  /** Every Task in the group, in upstream-first layout order. */
  readonly tasks: readonly SnapshotTaskSummary[];
  /** World bounds of the frame, header included. */
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
  /** Aggregate counts for the header bar and the collapsed summary. */
  readonly counts: Readonly<Record<TaskStatus, number>>;
  readonly collapsed: boolean;
}

export interface SpatialLayout {
  /** Every Task placed on the canvas, grouped or independent. */
  readonly nodes: AtlasNode[];
  readonly positions: ReadonlyMap<string, AtlasPosition>;
  readonly groups: readonly SpatialGroup[];
  /** Independent Tasks, in display order. */
  readonly standalone: readonly SnapshotTaskSummary[];
  /** Bounding container for the independent grid when non-empty. */
  readonly standaloneZone: StandaloneZone | null;
  readonly width: number;
  readonly height: number;
}

const countStatuses = (
  tasks: readonly SnapshotTaskSummary[],
): Record<TaskStatus, number> => {
  const counts: Record<TaskStatus, number> = {
    draft: 0,
    held: 0,
    queued: 0,
    dispatched: 0,
    finished: 0,
    cancelled: 0,
  };
  for (const task of tasks) {
    counts[task.status] += 1;
  }
  return counts;
};

interface GroupDraft {
  readonly rootId: string;
  readonly root: SnapshotTaskSummary;
  readonly tasks: readonly SnapshotTaskSummary[];
  readonly nodes: readonly AtlasNode[];
  readonly width: number;
  readonly height: number;
}

/**
 * Connect Tasks that share one of the three recorded relations, plus siblings
 * that share a Root Task which is itself loaded. The latter keeps a loaded tree
 * framed even when an intermediate parent is outside the bounded Snapshot.
 */
function relationAdjacency(
  tasks: readonly SnapshotTaskSummary[],
): Map<string, Set<string>> {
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
    if (task.parentTaskId !== null) link(task.parentTaskId, task.id);
    if (task.sourceTaskId !== null) link(task.sourceTaskId, task.id);
    for (const dependencyId of task.dependencies) link(dependencyId, task.id);
    if (task.rootTaskId !== task.id) link(task.rootTaskId, task.id);
  }
  return adjacency;
}

/** Split the loaded set into connected relation components, in display order. */
function relationComponents(
  tasks: readonly SnapshotTaskSummary[],
): SnapshotTaskSummary[][] {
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
function relationColumns(
  members: readonly SnapshotTaskSummary[],
): RelationColumns {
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
    if (task.parentTaskId !== null) link(task.parentTaskId, task.id);
    if (task.sourceTaskId !== null) link(task.sourceTaskId, task.id);
    for (const dependencyId of task.dependencies) link(dependencyId, task.id);
  }

  const rank = new Map<string, number>(members.map((task) => [task.id, 0]));
  const indegree = new Map<string, number>(
    members.map((task) => [task.id, predecessors.get(task.id)?.size ?? 0]),
  );
  const settled = new Set<string>();
  const ready = members
    .filter((task) => (indegree.get(task.id) ?? 0) === 0)
    .map((task) => task.id);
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

/** Lay a relation component out inside its own frame: columns left to right. */
function draftGroup(
  members: readonly SnapshotTaskSummary[],
  collapsedGroups: ReadonlySet<string>,
): GroupDraft {
  const ordered = [...members].sort(compareTasks);
  const { columns } = relationColumns(ordered);
  const layoutOrder = columns.flat();
  const anchor = layoutOrder[0] ?? ordered[0];
  const rootId = anchor.id;
  if (collapsedGroups.has(rootId)) {
    // A collapsed group is one summary card, so its frame is the card plus the
    // header band and padding: every other zone keeps its position.
    const anchorHeight = nodeHeightFor(anchor.status);
    return {
      rootId: anchor.id,
      root: anchor,
      tasks: layoutOrder,
      nodes: [
        {
          task: anchor,
          x: GROUP_PADDING,
          y: GROUP_HEADER_HEIGHT + GROUP_PADDING / 2,
        },
      ],
      width: NODE_WIDTH + GROUP_PADDING * 2,
      height: GROUP_HEADER_HEIGHT + anchorHeight + GROUP_PADDING * 1.5,
    };
  }

  const nodes: AtlasNode[] = [];
  let contentHeight = 0;
  columns.forEach((layer, column) => {
    const x = GROUP_PADDING + column * (NODE_WIDTH + TREE_GAP_X);
    let y = 0;
    for (const task of layer) {
      const height = nodeHeightFor(task.status);
      nodes.push({
        task,
        x,
        y: GROUP_HEADER_HEIGHT + GROUP_PADDING / 2 + y,
      });
      y += height + TREE_GAP_Y;
    }
    contentHeight = Math.max(contentHeight, Math.max(0, y - TREE_GAP_Y));
  });

  /* Frames hug the columns and rows that actually hold cards instead of a
     column-derived worst case, so a sparse component carries no empty width. */
  const contentRight = nodes.reduce(
    (max, node) => Math.max(max, node.x + NODE_WIDTH),
    NODE_WIDTH,
  );

  return {
    rootId,
    root: anchor,
    tasks: layoutOrder,
    nodes,
    width: contentRight + GROUP_PADDING,
    height: contentHeight + GROUP_HEADER_HEIGHT + GROUP_PADDING * 1.5,
  };
}

/**
 * Build the zones.
 *
 * Group frames stack in the left band by size (largest component first) so the
 * eye lands on the biggest body of work; independent Tasks (which have no
 * relation to route) tile into a width-aware grid to their right, so a flat
 * board stays readable instead of becoming one several-thousand-pixel-tall
 * column. The grid is ordered by creation and filled row-major, so a lifecycle
 * update that keeps a Task's created time preserves its slot.
 */
export function buildSpatialLayout(
  tasks: readonly SnapshotTaskSummary[],
  collapsedGroups: ReadonlySet<string> = new Set<string>(),
  standaloneColumns: number = DEFAULT_STANDALONE_COLUMNS,
): SpatialLayout {
  const columns = Math.max(
    1,
    Math.min(MAX_STANDALONE_COLUMNS, Math.floor(standaloneColumns) || 1),
  );
  const groupDrafts: GroupDraft[] = [];
  const standalone: SnapshotTaskSummary[] = [];

  for (const members of relationComponents(tasks)) {
    if (members.length === 1) {
      standalone.push(members[0]);
      continue;
    }
    const draft = draftGroup(members, collapsedGroups);
    groupDrafts.push(draft);
  }

  groupDrafts.sort(
    (a, b) =>
      b.tasks.length - a.tasks.length ||
      a.root.createdAtMs - b.root.createdAtMs ||
      (a.rootId < b.rootId ? -1 : a.rootId > b.rootId ? 1 : 0),
  );

  standalone.sort(compareTasks);

  const groups: SpatialGroup[] = [];
  const nodes: AtlasNode[] = [];
  const positions = new Map<string, AtlasPosition>();
  const useTwoColumns = columns > 1 && groupDrafts.length + (standalone.length > 0 ? 1 : 0) >= 3;

  // Pack groups into balanced columns (2 columns when multiple zones exist on
  // desktop, 1 column on narrow stages or tiny 1-group boards) so Fit stays in
  // a readable 55%–75% zoom range instead of shrinking a tall single tower.
  const colY = useTwoColumns ? [0, 0] : [0];
  const colWidth = useTwoColumns ? [0, 0] : [0];
  const groupPlacements: { draft: GroupDraft; col: number; y: number }[] = [];

  for (const draft of groupDrafts) {
    const hasDeps = draft.tasks.some(
      (task) => task.dependencies.length > 0 || task.sourceTaskId !== null,
    );
    const frameWidth = draft.width + (hasDeps ? GROUP_DEP_GUTTER_RIGHT : 0);
    const col = useTwoColumns && colY[1] < colY[0] ? 1 : 0;
    const y = colY[col];
    groupPlacements.push({
      draft: { ...draft, width: frameWidth },
      col,
      y,
    });
    colY[col] = y + draft.height + GROUP_GAP_Y;
    colWidth[col] = Math.max(colWidth[col], frameWidth);
  }

  const colX = useTwoColumns ? [0, colWidth[0] + GROUP_GAP_X] : [0];
  for (const { draft, col, y } of groupPlacements) {
    const x = colX[col];
    groups.push({
      rootId: draft.rootId,
      title: taskDisplayTitle({ id: draft.rootId, title: draft.root.title }),
      root: draft.root,
      tasks: draft.tasks,
      x,
      y,
      width: draft.width,
      height: draft.height,
      counts: countStatuses(draft.tasks),
      collapsed: collapsedGroups.has(draft.rootId),
    });
    for (const node of draft.nodes) {
      const placed = { task: node.task, x: x + node.x, y: y + node.y };
      nodes.push(placed);
      positions.set(node.task.id, { x: placed.x, y: placed.y });
    }
  }

  const colBottom = colY.map((y) => (y > 0 ? y - GROUP_GAP_Y : 0));
  const workflowBottom = Math.max(0, ...colBottom);
  const workflowWidth = useTwoColumns
    ? colWidth[1] > 0
      ? colX[1] + colWidth[1]
      : colWidth[0]
    : colWidth[0];

  let standaloneZone: StandaloneZone | null = null;
  let totalHeight = workflowBottom;
  let totalWidth = workflowWidth;

  if (standalone.length > 0) {
    const placeSideBySide = useTwoColumns && groupDrafts.length > 0;
    const targetCol = placeSideBySide ? (colBottom[1] <= colBottom[0] ? 1 : 0) : 0;
    const maxColumns = groupDrafts.length > 0 ? Math.min(columns, 4) : columns;
    // Balance the last row without adding another row of independent cards.
    const effectiveColumns = Math.ceil(standalone.length / Math.ceil(standalone.length / maxColumns));
    const zoneX = placeSideBySide ? colX[targetCol] : 0;
    const zoneY = placeSideBySide
      ? colBottom[targetCol] > 0
        ? colBottom[targetCol] + GROUP_GAP_Y
        : 0
      : workflowBottom > 0
        ? workflowBottom + ZONE_GAP_Y
        : 0;
    const usedColumns = Math.min(effectiveColumns, standalone.length);
    const gridStartX = zoneX + GROUP_PADDING;
    const gridStartY = zoneY + STANDALONE_HEADER_HEIGHT + GROUP_PADDING / 2;

    let rowY = gridStartY;
    for (let start = 0; start < standalone.length; start += effectiveColumns) {
      const rowTasks = standalone.slice(start, start + effectiveColumns);
      let rowHeight = 0;
      rowTasks.forEach((task, column) => {
        const placed = {
          task,
          x: gridStartX + column * (NODE_WIDTH + STANDALONE_GAP_X),
          y: rowY,
        };
        nodes.push(placed);
        positions.set(task.id, { x: placed.x, y: placed.y });
        rowHeight = Math.max(rowHeight, nodeHeightFor(task.status));
      });
      rowY += rowHeight + STANDALONE_GAP_Y;
    }

    const contentHeight = Math.max(0, rowY - STANDALONE_GAP_Y - gridStartY);
    const contentWidth =
      usedColumns * NODE_WIDTH + Math.max(0, usedColumns - 1) * STANDALONE_GAP_X;
    /* Size the zone to the columns and rows that are occupied, not to the
       neighbouring group column. A partly filled last row keeps its own
       width; it does not inherit empty room from another zone. */
    const usedRows = Math.ceil(standalone.length / effectiveColumns);
    const zoneWidth = contentWidth + GROUP_PADDING * 2;
    const zoneHeight =
      STANDALONE_HEADER_HEIGHT +
      (usedRows === 0 ? 0 : contentHeight) +
      GROUP_PADDING * 1.5;

    standaloneZone = {
      x: zoneX,
      y: zoneY,
      width: zoneWidth,
      height: zoneHeight,
      count: standalone.length,
      counts: countStatuses(standalone),
    };
    totalWidth = Math.max(totalWidth, zoneX + zoneWidth);
    totalHeight = Math.max(totalHeight, zoneY + zoneHeight);
  }

  return {
    nodes,
    positions,
    groups,
    standalone,
    standaloneZone,
    width: Math.max(totalWidth, NODE_WIDTH),
    height: Math.max(totalHeight, 148),
  };
}

/**
 * Edges for the canvas: the same three Hub relations, restricted to Tasks that
 * actually have a card. Routing reuses the shared bezier router so a moved card
 * re-routes through the same code path as an automatic layout.
 */
export function computeSpatialEdges(
  tasks: readonly SnapshotTaskSummary[],
  positions: ReadonlyMap<string, AtlasPosition>,
  options?: Parameters<typeof computeAtlasEdges>[2],
): AtlasEdge[] {
  return computeAtlasEdges(tasks, positions, options);
}

/** Re-exported so group rendering and the List keep one title rule. */
export { taskDisplayTitle };
