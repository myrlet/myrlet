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
 * - The Completed Dock is an index only. Every matched Task, including terminal
 *   history, remains locatable on the canvas.
 *
 * Pure functions only: the same Task list and collapse set always produce the
 * same positions.
 */

import type { SnapshotTaskSummary, TaskStatus } from "../api/types";
import { compareTasks, indexTasks } from "../model/taskIndex";
import { taskDisplayTitle } from "../model/taskDisplay";
import { NODE_HEIGHT, NODE_WIDTH, computeAtlasEdges } from "./workAtlasLayout";
import type { AtlasEdge, AtlasNode, AtlasPosition } from "./workAtlasLayout";

/** Gaps inside a group frame: header band, side padding, and inter-card spacing. */
export const GROUP_HEADER_HEIGHT = 44;
export const GROUP_PADDING = 16;
export const GROUP_GAP_Y = 24;
export const ZONE_GAP_X = 120;
/** Gutter between standalone columns: one grid step of breathing room. */
const STANDALONE_GAP_X = 12;
/** Standalone cards per row: `1` is the single column a narrow stage falls back to. */
export const DEFAULT_STANDALONE_COLUMNS = 3;
export const MAX_STANDALONE_COLUMNS = 8;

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
  /** Terminal Tasks whose cards live in the Completed Dock instead. */
  readonly archived: readonly SnapshotTaskSummary[];
  /** Standalone Tasks, in display order. */
  readonly standalone: readonly SnapshotTaskSummary[];
  readonly width: number;
  readonly height: number;
}

const countStatuses = (
  tasks: readonly SnapshotTaskSummary[],
): Record<TaskStatus, number> => {
  const counts: Record<TaskStatus, number> = {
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
      height: GROUP_HEADER_HEIGHT + NODE_HEIGHT + GROUP_PADDING * 2,
    };
  }

  const nodes: AtlasNode[] = [];
  const placed = new Set<string>();
  let slotCursor = 0;
  let maxDepth = 0;

  const place = (task: SnapshotTaskSummary, depth: number): void => {
    if (placed.has(task.id)) return;
    placed.add(task.id);
    maxDepth = Math.max(maxDepth, depth);
    const kids = (childrenByParent.get(task.id) ?? []).filter((kid) => !placed.has(kid.id));
    const startSlot = slotCursor;
    if (kids.length === 0) {
      nodes.push({ task, x: depth * (NODE_WIDTH + 56), y: startSlot * (NODE_HEIGHT + 20) });
      slotCursor += 1;
      return;
    }
    for (const kid of kids) place(kid, depth + 1);
    const centerSlot = (startSlot + slotCursor - 1) / 2;
    nodes.push({ task, x: depth * (NODE_WIDTH + 56), y: centerSlot * (NODE_HEIGHT + 20) });
  };

  place(root, 0);
  for (const task of ordered) {
    if (!placed.has(task.id)) {
      slotCursor += 1;
      place(task, 0);
    }
  }

  const contentWidth = maxDepth * (NODE_WIDTH + 56) + NODE_WIDTH;
  const contentHeight = Math.max(NODE_HEIGHT, (slotCursor - 1) * (NODE_HEIGHT + 20) + NODE_HEIGHT);
  const offsetNodes = nodes.map((node) => ({
    task: node.task,
    x: node.x + GROUP_PADDING,
    y: node.y + GROUP_HEADER_HEIGHT + GROUP_PADDING / 2,
  }));

  return {
    rootId,
    root,
    tasks: ordered,
    nodes: offsetNodes,
    width: contentWidth + GROUP_PADDING * 2,
    height: contentHeight + GROUP_HEADER_HEIGHT + GROUP_PADDING * 2,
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
       orphaned child whose root is archived does not. */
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
  let leftY = 0;
  let leftWidth = 0;

  for (const draft of groupDrafts) {
    groups.push({
      rootId: draft.rootId,
      title: taskDisplayTitle({ id: draft.rootId, title: draft.root.title }),
      root: draft.root,
      tasks: draft.tasks,
      x: 0,
      y: leftY,
      width: draft.width,
      height: draft.height,
      counts: countStatuses(draft.tasks),
      collapsed: collapsedGroups.has(draft.rootId),
    });
    for (const node of draft.nodes) {
      const placed = { task: node.task, x: node.x, y: leftY + node.y };
      nodes.push(placed);
      positions.set(node.task.id, { x: placed.x, y: placed.y });
    }
    leftY += draft.height + GROUP_GAP_Y;
    leftWidth = Math.max(leftWidth, draft.width);
  }

  const standaloneX = leftWidth > 0 ? leftWidth + ZONE_GAP_X : 0;
  const standaloneRows = Math.ceil(standalone.length / columns);
  standalone.forEach((task, index) => {
    const column = index % columns;
    const row = Math.floor(index / columns);
    const placed = {
      task,
      x: standaloneX + column * (NODE_WIDTH + STANDALONE_GAP_X),
      y: row * (NODE_HEIGHT + GROUP_GAP_Y),
    };
    nodes.push(placed);
    positions.set(task.id, { x: placed.x, y: placed.y });
  });

  const standaloneWidth =
    standalone.length === 0
      ? 0
      : columns * NODE_WIDTH + (columns - 1) * STANDALONE_GAP_X;

  return {
    nodes,
    positions,
    groups,
    archived: [],
    standalone,
    width: Math.max(leftWidth, standaloneX + standaloneWidth, NODE_WIDTH),
    height: Math.max(
      leftY > 0 ? leftY - GROUP_GAP_Y : 0,
      standaloneRows > 0 ? standaloneRows * NODE_HEIGHT + (standaloneRows - 1) * GROUP_GAP_Y : 0,
      NODE_HEIGHT,
    ),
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
): AtlasEdge[] {
  return computeAtlasEdges(tasks, positions);
}
