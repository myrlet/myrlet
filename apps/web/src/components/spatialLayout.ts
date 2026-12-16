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
import { compareTasks, countStatuses } from "../model/taskIndex";
import { taskDisplayTitle } from "../model/taskDisplay";
import { NODE_HEIGHT, NODE_HEIGHT_COMPACT, NODE_WIDTH, nodeHeightFor } from "./workAtlasLayout";
import { relationColumns, relationComponents, visitTaskSources } from "../model/topologyGraph";
import type { AtlasNode, AtlasPosition } from "./workAtlasLayout";

/** Gaps inside a group frame: header band, side padding, and inter-card spacing. */
export const GROUP_HEADER_HEIGHT = 44;
export const GROUP_PADDING = 16;
export const GROUP_GAP_X = 32;
export const GROUP_GAP_Y = 24;
export const ZONE_GAP_Y = 18;
export const STANDALONE_HEADER_HEIGHT = 38;
/** Gutter between standalone columns and rows. */
const STANDALONE_GAP_X = 14;
const STANDALONE_GAP_Y = 12;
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

interface GroupDraft {
  readonly rootId: string;
  readonly root: SnapshotTaskSummary;
  readonly tasks: readonly SnapshotTaskSummary[];
  readonly nodes: readonly AtlasNode[];
  readonly width: number;
  readonly height: number;
}

/** Lay a relation component out inside its own frame: columns left to right. */
function draftGroup(
  members: readonly SnapshotTaskSummary[],
  collapsedGroups: ReadonlySet<string>,
  fitScale?: (width: number, height: number) => number,
): GroupDraft {
  const { columns } = relationColumns(members);
  const layoutOrder = columns.flat();
  const anchor = layoutOrder[0] ?? members[0];
  const rootId = anchor.id;
  if (collapsedGroups.has(rootId)) {
    // A collapsed group is one summary card, so its frame is the card plus the
    // header band and padding: every other zone keeps its position.
    const anchorHeight = nodeHeightFor(anchor);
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

  // On a wide single workflow, a long sibling rank can dominate Fit. Give it
  // a second lane if it reduces the tallest stack. Never split a chain, move a
  // dependency ahead of its source or change rank order on a status update.
  const tallest = Math.max(...columns.map(layer => layer.length));
  // Compare the tightest single stack with the full-height spread. Basing
  // the decision on fixed bounds keeps a status change from moving lanes.
  const widthFor = (lanes: number) => GROUP_PADDING * 2 + lanes * (NODE_WIDTH + TREE_GAP_X) - TREE_GAP_X;
  const heightFor = (rows: number, height: number) =>
    GROUP_HEADER_HEIGHT + GROUP_PADDING * 2 + rows * (height + TREE_GAP_Y) - TREE_GAP_Y;
  const spreadRows = Math.max(...columns.map(layer => layer.length === tallest ? Math.ceil(tallest / 2) : layer.length));
  const spread = fitScale && tallest >= 6 && columns.filter(layer => layer.length === tallest).length === 1 &&
    fitScale(widthFor(columns.length + 1), heightFor(spreadRows, NODE_HEIGHT)) >
      fitScale(widthFor(columns.length), heightFor(tallest, NODE_HEIGHT_COMPACT));
  const lanes = columns.flatMap(layer => {
    if (!spread || layer.length !== tallest) return [layer];
    // Keep tasks with successors on the downstream side. Preserve order
    // within both sets so a refresh cannot swap unrelated cards.
    const upstream = new Set<string>();
    for (const task of members) visitTaskSources(task, id => upstream.add(id));
    const ordered = [...layer.filter(task => !upstream.has(task.id)), ...layer.filter(task => upstream.has(task.id))];
    const middle = Math.ceil(layer.length / 2);
    return [ordered.slice(0, middle), ordered.slice(middle)];
  });
  const rows = Math.max(...lanes.map(lane => lane.length));
  const nodes: AtlasNode[] = [];
  let contentHeight = 0;
  lanes.forEach((layer, column) => {
    const x = GROUP_PADDING + column * (NODE_WIDTH + TREE_GAP_X);
    // The aligned row gaps carry links past the second lane. Centre the
    // upstream and downstream stacks on their shared branch point.
    let y = spread ? (rows - layer.length) * (NODE_HEIGHT + TREE_GAP_Y) / 2 : 0;
    for (const task of layer) {
      const height = nodeHeightFor(task);
      const top = y + (spread ? (NODE_HEIGHT - height) / 2 : 0);
      nodes.push({ task, x, y: GROUP_HEADER_HEIGHT + GROUP_PADDING / 2 + top });
      contentHeight = Math.max(contentHeight, top + height);
      y += (spread ? NODE_HEIGHT : height) + TREE_GAP_Y;
    }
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
  fitScale?: (width: number, height: number) => number,
): SpatialLayout {
  const columns = Math.max(
    1,
    Math.min(MAX_STANDALONE_COLUMNS, Math.floor(standaloneColumns) || 1),
  );
  const groupDrafts: GroupDraft[] = [];
  const standalone: SnapshotTaskSummary[] = [];

  const components = relationComponents(tasks);
  for (const members of components) {
    if (members.length === 1) {
      standalone.push(members[0]);
      continue;
    }
    const draft = draftGroup(members, collapsedGroups, components.length === 1 ? fitScale : undefined);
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
        rowHeight = Math.max(rowHeight, nodeHeightFor(task));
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
