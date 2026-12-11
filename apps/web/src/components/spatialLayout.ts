/**
 * Spatial canvas layout: three semantic zones, deterministic.
 *
 * The canvas stops tiling every Task into one grid. Instead it separates the
 * loaded set by what a reader actually needs:
 *
 * - **Tree groups** (Zone 1): a Root Task with children becomes a framed group
 *   whose title band sits above its tree spine. Collapsing a group shrinks it to
 *   one summary card without moving any other zone.
 * - **Standalone Tasks** (Zone 2): matching Tasks of any status
 *   Tasks that own no tree and connect to nothing visible are laid out in a
 *   readable column beside Zone 1.
 *
 * Every matched Task, including terminal history, remains locatable on the
 * canvas. There is no separate archive projection.
 *
 * Pure functions only: the same Task list and collapse set always produce the
 * same positions.
 */

import type { SnapshotTaskSummary, TaskStatus } from "../api/types";
import { compareTasks, indexTasks } from "../model/taskIndex";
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
/** Vertical gap between sibling cards inside a DAG tree. */
const TREE_GAP_Y = 22;
/** Horizontal gap between tree depth columns. */
const TREE_GAP_X = 64;
/** Extra right-side gutter inside a group frame for cross-row dependency curves. */
const GROUP_DEP_GUTTER_RIGHT = 32;
/** Standalone cards per row: `1` is the single column a narrow stage falls back to. */
export const DEFAULT_STANDALONE_COLUMNS = 3;
export const MAX_STANDALONE_COLUMNS = 8;

/** Dashed container framing independent (non-DAG) Tasks below the workflow zone. */
export interface StandaloneZone {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
  readonly count: number;
  readonly counts: Readonly<Record<TaskStatus, number>>;
}

/** One framed tree on the canvas. */
export interface SpatialGroup {
  readonly rootId: string;
  readonly title: string;
  readonly root: SnapshotTaskSummary;
  /** Every Task in the group, root first. */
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
  /** Every Task placed on the canvas, grouped or standalone. */
  readonly nodes: AtlasNode[];
  readonly positions: ReadonlyMap<string, AtlasPosition>;
  readonly groups: readonly SpatialGroup[];
  /** Standalone Tasks, in display order. */
  readonly standalone: readonly SnapshotTaskSummary[];
  /** Bounding container for the standalone grid when non-empty. */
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

/** Lay a tree out inside its own frame: spine left to right, parents centered. */
function draftGroup(
  rootId: string,
  members: readonly SnapshotTaskSummary[],
  collapsed: boolean,
): GroupDraft {
  const ordered = [...members].sort(compareTasks);
  const { byId, childrenByParent } = indexTasks(ordered);
  const root = byId.get(rootId) ?? ordered[0];

  if (collapsed) {
    // A collapsed group is one summary card, so its frame is the card plus the
    // header band and padding: every other zone keeps its position.
    const rootHeight = nodeHeightFor(root.status);
    return {
      rootId,
      root,
      tasks: ordered,
      nodes: [
        {
          task: root,
          x: GROUP_PADDING,
          y: GROUP_HEADER_HEIGHT + GROUP_PADDING / 2,
        },
      ],
      width: NODE_WIDTH + GROUP_PADDING * 2,
      height: GROUP_HEADER_HEIGHT + rootHeight + GROUP_PADDING * 1.5,
    };
  }

  const nodes: AtlasNode[] = [];
  const placed = new Set<string>();
  let yCursor = 0;

  const place = (task: SnapshotTaskSummary, depth: number): { top: number; bottom: number } => {
    const height = nodeHeightFor(task.status);
    if (placed.has(task.id)) return { top: yCursor, bottom: yCursor + height };
    placed.add(task.id);
    const kids = (childrenByParent.get(task.id) ?? []).filter((kid) => !placed.has(kid.id));
    if (kids.length === 0) {
      const top = yCursor;
      nodes.push({ task, x: depth * (NODE_WIDTH + TREE_GAP_X), y: top });
      yCursor = top + height + TREE_GAP_Y;
      return { top, bottom: top + height };
    }
    let spanTop = Infinity;
    let spanBottom = -Infinity;
    for (const kid of kids) {
      const span = place(kid, depth + 1);
      spanTop = Math.min(spanTop, span.top);
      spanBottom = Math.max(spanBottom, span.bottom);
    }
    const centerY = Math.max(0, (spanTop + spanBottom - height) / 2);
    nodes.push({ task, x: depth * (NODE_WIDTH + TREE_GAP_X), y: centerY });
    return {
      top: Math.min(spanTop, centerY),
      bottom: Math.max(spanBottom, centerY + height),
    };
  };

  place(root, 0);
  for (const task of ordered) {
    if (!placed.has(task.id)) {
      place(task, 0);
    }
  }

  const offsetNodes = nodes.map((node) => ({
    task: node.task,
    x: node.x + GROUP_PADDING,
    y: node.y + GROUP_HEADER_HEIGHT + GROUP_PADDING / 2,
  }));
  /* Frames hug the columns and rows that actually hold cards instead of a
     depth-derived worst case, so a sparse tree does not carry empty width. */
  const contentRight = offsetNodes.reduce(
    (max, node) => Math.max(max, node.x + NODE_WIDTH),
    NODE_WIDTH,
  );
  const contentBottom = offsetNodes.reduce(
    (max, node) => Math.max(max, node.y + nodeHeightFor(node.task.status)),
    GROUP_HEADER_HEIGHT,
  );

  return {
    rootId,
    root,
    tasks: ordered,
    nodes: offsetNodes,
    width: contentRight + GROUP_PADDING,
    height: contentBottom + GROUP_PADDING / 2,
  };
}

/**
 * Build the zones.
 *
 * Group frames stack in the left band by size (largest tree first) so the eye
 * lands on the biggest body of work; standalone Tasks (which have no relation
 * to route) tile into a width-aware grid to their right, so a flat board stays
 * readable instead of becoming one several-thousand-pixel-tall column. The grid
 * is ordered by creation and filled row-major, so a lifecycle update that keeps
 * a Task's created time preserves its slot.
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
  const byRoot = new Map<string, SnapshotTaskSummary[]>();
  for (const task of tasks) {
    const members = byRoot.get(task.rootTaskId);
    if (members) members.push(task);
    else byRoot.set(task.rootTaskId, [task]);
  }

  const groupDrafts: GroupDraft[] = [];
  const standalone: SnapshotTaskSummary[] = [];
  for (const [rootId, members] of byRoot) {
    /* A frame is for a tree. A single Task without children is either a
       standalone card (no relations) or a lone node that keeps its edge, but
       neither earns a frame around it. */
    /* A real parent-child pair inside this block is what earns a frame; an
       orphaned child whose root is absent from the loaded set does not. */
    const memberIds = new Set(members.map((task) => task.id));
    const hasChildren = members.some(
      (task) =>
        task.parentTaskId !== null &&
        task.parentTaskId !== task.id &&
        memberIds.has(task.parentTaskId),
    );
    if (members.length === 1 && !hasChildren) {
      standalone.push(members[0]);
      continue;
    }
    groupDrafts.push(draftGroup(rootId, members, collapsedGroups.has(rootId)));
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
    const effectiveColumns = placeSideBySide ? Math.min(columns, 4) : columns;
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
    const zoneWidth = contentWidth + GROUP_PADDING * 2 + GROUP_DEP_GUTTER_RIGHT;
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
