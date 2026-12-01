/**
 * Spatial canvas layout: three semantic zones, deterministic.
 *
 * The canvas stops tiling every Task into one grid. Instead it separates the
 * loaded set by what a reader actually needs:
 *
 * - **Tree groups** (Zone 1): a Root Task with children becomes a framed group
 *   whose title band sits above its tree spine. Collapsing a group shrinks it to
 *   one summary card without moving any other zone.
 * - **Standalone active Tasks** (Zone 2): `dispatched`, `queued`, and `held`
 *   Tasks that own no tree and connect to nothing visible are laid out in a
 *   readable column beside Zone 1.
 * - **Archive** (Zone 3): terminal Tasks (`finished`, `cancelled`) with no
 *   relation to a non-terminal Task leave the canvas entirely and are listed in
 *   the Completed Dock.
 *
 * Pure functions only: the same Task list and collapse set always produce the
 * same positions.
 */

import type { SnapshotTaskSummary, TaskStatus } from "../api/types";
import { compareTasks, indexTasks } from "../model/taskIndex";
import { shortId } from "../model/shortId";
import { NODE_HEIGHT, NODE_WIDTH, computeAtlasEdges } from "./workAtlasLayout";
import type { AtlasEdge, AtlasNode, AtlasPosition } from "./workAtlasLayout";

/** Terminal states belong to the archive unless an active Task still needs them. */
const TERMINAL: ReadonlySet<TaskStatus> = new Set<TaskStatus>(["finished", "cancelled"]);

/** Gaps inside a group frame: header band, side padding, and inter-card spacing. */
export const GROUP_HEADER_HEIGHT = 44;
export const GROUP_PADDING = 16;
export const GROUP_GAP_Y = 24;
export const ZONE_GAP_X = 120;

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
  /** Standalone active Tasks, in display order. */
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

/** A Task's related Task ids, across the three real Hub relations. */
function relatedIds(task: SnapshotTaskSummary, byId: ReadonlyMap<string, SnapshotTaskSummary>) {
  const ids = new Set<string>();
  if (task.parentTaskId !== null) ids.add(task.parentTaskId);
  if (task.sourceTaskId !== null) ids.add(task.sourceTaskId);
  for (const dependency of task.dependencies) ids.add(dependency);
  for (const candidate of byId.values()) {
    if (candidate.parentTaskId === task.id || candidate.sourceTaskId === task.id) {
      ids.add(candidate.id);
    }
  }
  return ids;
}

/**
 * A terminal Task stays on the canvas only when an active Task still points at
 * it; otherwise its card is archive material.
 */
function isArchivable(
  task: SnapshotTaskSummary,
  byId: ReadonlyMap<string, SnapshotTaskSummary>,
): boolean {
  if (!TERMINAL.has(task.status)) {
    return false;
  }
  for (const relatedId of relatedIds(task, byId)) {
    const related = byId.get(relatedId);
    if (related && !TERMINAL.has(related.status)) {
      return false;
    }
  }
  return true;
}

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
 * Build the three zones.
 *
 * Group frames stack in the left band by size (largest tree first) so the eye
 * lands on the biggest body of work; standalone active Tasks form a single
 * column to their right; the archive leaves the canvas.
 */
export function buildSpatialLayout(
  tasks: readonly SnapshotTaskSummary[],
  collapsedGroups: ReadonlySet<string> = new Set<string>(),
): SpatialLayout {
  const byId = new Map<string, SnapshotTaskSummary>(tasks.map((task) => [task.id, task]));

  const archived: SnapshotTaskSummary[] = [];
  const onCanvas: SnapshotTaskSummary[] = [];
  for (const task of tasks) {
    if (isArchivable(task, byId)) archived.push(task);
    else onCanvas.push(task);
  }
  archived.sort((a, b) => (b.finishedAtMs ?? b.updatedAtMs) - (a.finishedAtMs ?? a.updatedAtMs));

  const onCanvasIds = new Set(onCanvas.map((task) => task.id));
  const byRoot = new Map<string, SnapshotTaskSummary[]>();
  for (const task of onCanvas) {
    const members = byRoot.get(task.rootTaskId);
    if (members) members.push(task);
    else byRoot.set(task.rootTaskId, [task]);
  }

  /* A single-Task block whose Task owns no visible relation is standalone; a
     lone Task that is referenced by, or depends on, another stays a "group of
     one" so its edge still has both endpoints on the canvas. */
  const connected = new Set<string>();
  for (const task of onCanvas) {
    for (const relatedId of relatedIds(task, byId)) {
      if (onCanvasIds.has(relatedId) && relatedId !== task.id) {
        connected.add(task.id);
        connected.add(relatedId);
      }
    }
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
      title: draft.root.title || shortId(draft.rootId),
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
  let standaloneY = 0;
  let standaloneWidth = 0;
  for (const task of standalone) {
    const placed = { task, x: standaloneX, y: standaloneY };
    nodes.push(placed);
    positions.set(task.id, { x: placed.x, y: placed.y });
    standaloneY += NODE_HEIGHT + GROUP_GAP_Y;
    standaloneWidth = NODE_WIDTH;
  }

  return {
    nodes,
    positions,
    groups,
    archived,
    standalone,
    width: Math.max(leftWidth, standaloneX + standaloneWidth, NODE_WIDTH),
    height: Math.max(
      leftY > 0 ? leftY - GROUP_GAP_Y : 0,
      standaloneY > 0 ? standaloneY - GROUP_GAP_Y : 0,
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
