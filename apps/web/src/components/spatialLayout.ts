/** Deterministic Topology layout. Preserve upstream ranks within each workflow,
 * then pack live workflows, independent work and ended workflows in reading order. */
import type { SnapshotTaskSummary, TaskStatus } from "../api/types";
import { isTaskTerminal } from "../model/taskState";
import { compareTasks, countStatuses } from "../model/taskIndex";
import { taskDisplayTitle } from "../model/taskDisplay";
import { NODE_HEIGHT, NODE_HEIGHT_COMPACT, NODE_WIDTH, nodeHeightFor } from "./workAtlasLayout";
import { relationColumns, relationComponents, visitTaskSources } from "../model/topologyGraph";
import type { AtlasNode, AtlasPosition } from "./workAtlasLayout";

/** Gaps inside a group frame: header band, side padding, and inter-card spacing. */
export const GROUP_HEADER_HEIGHT = 44;
export const GROUP_PADDING = 16;
const GROUP_GAP_X = 32;
const GROUP_GAP_Y = 24;
const ZONE_GAP_Y = 18;
export const STANDALONE_HEADER_HEIGHT = 38;
/** Gutter between standalone columns and rows. */
const STANDALONE_GAP_X = 14;
const STANDALONE_GAP_Y = 12;
/** Vertical gap between cards inside a relation column. */
const TREE_GAP_Y = 22;
/** Horizontal gap between relation columns (upstream → downstream). */
const TREE_GAP_X = 64;
/** Extra right-side gutter inside a group frame for cross-row dependency curves. */
export const FRAME_RIGHT_GUTTER = 76;
const ENDED_ROW_HEIGHT = 78;
const ENDED_ROW_GAP = 2;
/** Standalone cards per row: `1` is the single column a narrow stage falls back to. */
const DEFAULT_STANDALONE_COLUMNS = 3;
export const MAX_STANDALONE_COLUMNS = 8;

/** Bounds of the independent grid beside or below the workflow zone. */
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
  readonly ended: boolean;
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
  readonly ended: boolean;
  readonly collapsed: boolean;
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
  expandedEnded: ReadonlySet<string>,
  fitScale?: (width: number, height: number) => number,
): GroupDraft {
  const { columns } = relationColumns(members);
  const layoutOrder = columns.flat();
  const anchor = layoutOrder[0] ?? members[0];
  const rootId = anchor.id;
  const ended = members.every(isTaskTerminal);
  const collapsed = ended ? !expandedEnded.has(rootId) : collapsedGroups.has(rootId);
  if (ended && collapsed) {
    return { rootId, root: anchor, tasks: layoutOrder, ended, collapsed, nodes: [], width: NODE_WIDTH, height: ENDED_ROW_HEIGHT };
  }
  if (collapsed) {
    const anchorHeight = nodeHeightFor(anchor.status);
    return {
      ended, collapsed, rootId: anchor.id,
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

  // On a wide workflow, a long sibling rank can dominate Fit. Give it
  // a second lane if it reduces the tallest stack. Never split a chain, move a
  // dependency ahead of its source or change rank order on a status update.
  let tallest = 0, secondTallest = 0;
  for (const { length } of columns) {
    secondTallest = Math.max(secondTallest, Math.min(tallest, length));
    tallest = Math.max(tallest, length);
  }
  // Compare the tightest single stack with the full-height spread. Basing
  // the decision on fixed bounds keeps a status change from moving lanes.
  const widthFor = (lanes: number) => GROUP_PADDING * 2 + lanes * (NODE_WIDTH + TREE_GAP_X) - TREE_GAP_X;
  const heightFor = (rows: number, height: number) =>
    GROUP_HEADER_HEIGHT + GROUP_PADDING * 2 + rows * (height + TREE_GAP_Y) - TREE_GAP_Y;
  const spreadRows = Math.max(Math.ceil(tallest / 2), secondTallest);
  const spread = fitScale && tallest >= 6 && secondTallest < tallest &&
    fitScale(widthFor(columns.length + 1), heightFor(spreadRows, NODE_HEIGHT)) >
      fitScale(widthFor(columns.length), heightFor(tallest, NODE_HEIGHT_COMPACT));
  const lanes = !spread ? columns : columns.flatMap(layer => {
    if (layer.length !== tallest) return [layer];
    // Keep tasks with successors on the downstream side. Preserve order
    // within both sets so a refresh cannot swap unrelated cards.
    const upstream = new Set<string>();
    for (const task of members) visitTaskSources(task, id => upstream.add(id));
    const ordered = [...layer.filter(task => !upstream.has(task.id)), ...layer.filter(task => upstream.has(task.id))];
    const middle = Math.ceil(layer.length / 2);
    return [ordered.slice(0, middle), ordered.slice(middle)];
  });
  const rowHeights = spread
    ? lanes.map(lane => lane.reduce((max, task) => Math.max(max, nodeHeightFor(task.status)), 0))
    : [];
  const stackHeight = rowHeights.reduce((max, height, i) =>
    Math.max(max, lanes[i].length * (height + TREE_GAP_Y)), 0);
  const nodes: AtlasNode[] = [];
  let contentHeight = 0;
  let contentRight = NODE_WIDTH;
  lanes.forEach((layer, column) => {
    const x = GROUP_PADDING + column * (NODE_WIDTH + TREE_GAP_X);
    if (layer.length) contentRight = Math.max(contentRight, x + NODE_WIDTH);
    // The aligned row gaps carry links past the second lane. Centre the
    // upstream and downstream stacks on their shared branch point.
    const rowHeight = rowHeights[column];
    let y = spread ? Math.max(0, (stackHeight - layer.length * (rowHeight + TREE_GAP_Y)) / 2) : 0;
    for (const task of layer) {
      const height = nodeHeightFor(task.status);
      const top = y + (spread ? (rowHeight - height) / 2 : 0);
      nodes.push({ task, x, y: GROUP_HEADER_HEIGHT + GROUP_PADDING / 2 + top });
      contentHeight = Math.max(contentHeight, top + height);
      y += (spread ? rowHeight : height) + TREE_GAP_Y;
    }
  });

  return {
    ended, collapsed, rootId,
    root: anchor,
    tasks: layoutOrder,
    nodes,
    width: contentRight + GROUP_PADDING,
    height: contentHeight + GROUP_HEADER_HEIGHT + GROUP_PADDING * 1.5,
  };
}

/** Capture this priority on entry or Arrange. An ordinary status change updates
 * the card in its existing slot, including a Worker moving in and out of Idle. */
export function placementPriority(task: SnapshotTaskSummary): number {
  switch (task.status) {
    case "running": case "starting": case "closing": return 0;
    case "queued": case "held": return 1;
    case "idle": return 2;
    case "finished": case "cancelled": return 4;
    default: return 3;
  }
}

interface LayoutChoices {
  readonly expandedEnded?: ReadonlySet<string>;
  readonly priorities?: ReadonlyMap<string, number>;
}

/** Pack whole workflows on shelves, never split a dependency chain across rows. */
function packGroups(drafts: readonly GroupDraft[], limit: number) {
  let x = 0, y = 0, width = 0, height = 0;
  const placed = drafts.map(draft => {
    if (x && x + draft.width > limit) {
      x = 0;
      y = height + GROUP_GAP_Y;
    }
    const position = { draft, x, y };
    width = Math.max(width, x + draft.width);
    height = Math.max(height, y + draft.height);
    x += draft.width + GROUP_GAP_X;
    return position;
  });
  return { placed, width, height };
}

export function buildSpatialLayout(
  tasks: readonly SnapshotTaskSummary[],
  collapsedGroups: ReadonlySet<string> = new Set<string>(),
  standaloneColumns: number = DEFAULT_STANDALONE_COLUMNS,
  fitScale?: (width: number, height: number) => number,
  { expandedEnded = new Set<string>(), priorities }: LayoutChoices = {},
): SpatialLayout {
  const columns = Math.max(1, Math.min(MAX_STANDALONE_COLUMNS, Math.floor(standaloneColumns) || 1));
  const live: GroupDraft[] = [], ended: GroupDraft[] = [], folded: GroupDraft[] = [];
  const standalone: SnapshotTaskSummary[] = [];
  const priority = (task: SnapshotTaskSummary) => priorities?.get(task.id) ?? placementPriority(task);
  for (const members of relationComponents(tasks)) {
    if (members.length === 1) {
      standalone.push(members[0]);
      continue;
    }
    const draft = draftGroup(members, collapsedGroups, expandedEnded, fitScale);
    const target = !draft.ended ? live : draft.collapsed ? folded : ended;
    // Only a same-column or backwards route uses the outside gutter.
    const xs = new Map<string, number>();
    for (const node of draft.nodes) xs.set(node.task.id, node.x);
    const gutter = draft.nodes.some(({ task, x }) => task.dependencies.some(d => (xs.get(d.taskId) ?? -1) >= x) ||
      (task.sourceTaskId !== null && (xs.get(task.sourceTaskId) ?? -1) >= x));
    target.push(gutter ? { ...draft, width: draft.width + FRAME_RIGHT_GUTTER } : draft);
  }
  live.sort((a, b) => b.tasks.length - a.tasks.length || compareTasks(a.root, b.root));
  standalone.sort((a, b) => priority(a) - priority(b) || compareTasks(a, b));

  // Start a fresh row at a status boundary when it costs no extra rows.
  const runs: SnapshotTaskSummary[][] = [];
  for (const task of standalone) {
    const last = runs.at(-1);
    if (!last || priority(last[0]) !== priority(task)) runs.push([task]);
    else last.push(task);
  }
  const nodes: AtlasNode[] = [];
  const groups: SpatialGroup[] = [];
  function place(draft: GroupDraft, x: number, y: number) {
    const { root, rootId, tasks, collapsed, ended, width, height } = draft;
    groups.push({ rootId, root, tasks, collapsed, ended, width, height, x, y,
      title: taskDisplayTitle(root), counts: countStatuses(tasks) });
    for (const node of draft.nodes) nodes.push({ task: node.task, x: x + node.x, y: y + node.y });
  }

  const step = NODE_WIDTH + TREE_GAP_X;
  const widest = Math.max(0, ...live.map(d => d.width));
  const available = Math.max(widest, columns * step - TREE_GAP_X + GROUP_PADDING * 2);
  const gridGap = live.length ? TREE_GAP_X : STANDALONE_GAP_X;
  const maxCols = Math.max(columns, Math.floor((widest + TREE_GAP_X - GROUP_PADDING * 2) / step));
  const limit = Math.min(maxCols, MAX_STANDALONE_COLUMNS);
  const rowStep = ENDED_ROW_HEIGHT + ENDED_ROW_GAP;
  // On short, wide stages, a grid beside the workflow can leave room for a
  // single row of ended chains below both, without shrinking the live cards.
  // Measure every candidate, emitting card coordinates only for the winner.
  function visitRows(
    used: number,
    separate: boolean,
    visit?: (task: SnapshotTaskSummary, column: number, y: number) => void,
  ) {
    let y = 0;
    for (const run of separate ? runs : [standalone]) {
      for (let i = 0; i < run.length; i += used) {
        let height = 0;
        const end = Math.min(i + used, run.length);
        for (let j = i; j < end; j++) {
          height = Math.max(height, nodeHeightFor(run[j].status));
          visit?.(run[j], j - i, y);
        }
        y += height + STANDALONE_GAP_Y;
      }
    }
    return Math.max(0, y - STANDALONE_GAP_Y);
  }
  // Only the column count affects the grid. Reuse its dimensions across shelf widths and placements.
  function measureGrid(cols: number) {
    const rows = Math.ceil(standalone.length / cols);
    const separate = runs.reduce((sum, run) => sum + Math.ceil(run.length / cols), 0) === rows;
    const used = separate
      ? Math.max(0, ...runs.map(run => Math.ceil(run.length / Math.ceil(run.length / cols))))
      : Math.ceil(standalone.length / rows);
    const gridWidth = used ? used * (NODE_WIDTH + gridGap) - gridGap + GROUP_PADDING * 2 : 0;
    const gridHeight = rows ? STANDALONE_HEADER_HEIGHT + GROUP_PADDING * 1.5 + visitRows(used, separate) : 0;
    return { used, gridWidth, gridHeight, separate };
  }
  const grids = Array.from({ length: fitScale ? limit : 1 }, (_, i) => measureGrid(limit - i));
  function candidate(
    measured: ReturnType<typeof measureGrid>,
    layout: "stack" | "sideSummaries" | "sideGrid",
    top: ReturnType<typeof packGroups>,
  ) {
    const { gridWidth, gridHeight } = measured;
    const sideGrid = layout === "sideGrid";
    const beside = layout === "sideSummaries";
    const gridX = sideGrid ? top.width + GROUP_GAP_X : 0;
    const gridY = sideGrid ? GROUP_HEADER_HEIGHT - STANDALONE_HEADER_HEIGHT : top.height ? top.height + ZONE_GAP_Y : 0;
    const summaryX = beside ? gridWidth + GROUP_GAP_X + GROUP_PADDING : GROUP_PADDING;
    const summaryY = sideGrid ? Math.max(top.height, gridY + gridHeight) + ZONE_GAP_Y
      : gridY + (beside || !standalone.length ? 0 : gridHeight + ZONE_GAP_Y);
    const contentWidth = Math.max(top.width, gridX + gridWidth);
    const columnsBelow = Math.floor((contentWidth - 2 * GROUP_PADDING + GROUP_GAP_X) / (NODE_WIDTH + GROUP_GAP_X));
    const summaryCols = sideGrid ? Math.max(1, Math.min(folded.length, columnsBelow))
      : beside ? 1 : Math.min(columns, Math.max(1, Math.ceil(folded.length / 8)));
    const summaryHeight = Math.ceil(folded.length / summaryCols) * rowStep;
    const summaryWidth = summaryX + (summaryCols - 1) * (NODE_WIDTH + GROUP_GAP_X) + NODE_WIDTH + GROUP_PADDING;
    const width = Math.max(contentWidth, folded.length ? summaryWidth : 0);
    const height = Math.max(top.height, standalone.length ? gridY + gridHeight : 0, folded.length ? summaryY + summaryHeight : 0);
    const scale = fitScale?.(width, height) ?? 1;
    return { top, gridX, gridY, ...measured, summaryX, summaryY, summaryCols, width, height, scale };
  }
  const canShare = !!(standalone.length && folded.length);
  const initialTop = packGroups(live, available);
  let best = candidate(grids[0], canShare ? "sideSummaries" : "stack", initialTop);
  if (fitScale) {
    const widths = new Set([available]);
    for (let n = 1; n <= Math.min(live.length, MAX_STANDALONE_COLUMNS); n++) {
      widths.add(n * (widest + GROUP_GAP_X) - GROUP_GAP_X);
    }
    for (const width of widths) {
      const top = width === available ? initialTop : packGroups(live, width);
      for (const grid of grids) {
        for (const layout of ["stack", "sideSummaries", "sideGrid"] as const) {
          if (layout === "sideSummaries" && !canShare) continue;
          if (layout === "sideGrid" && (!live.length || !standalone.length)) continue;
          const next = candidate(grid, layout, top);
          // At the Fit ceiling, a taller single column can tie a full row.
          // Separate states only when that does not cost another row.
          const sameFit = next.scale === best.scale && next.gridHeight <= best.gridHeight;
          if (next.scale > best.scale || (sameFit && next.separate && !best.separate)) best = next;
        }
      }
    }
  }
  for (const { draft, x, y } of best.top.placed) place(draft, x, y);
  const standaloneZone = standalone.length ? {
    x: best.gridX, y: best.gridY, width: best.gridWidth, height: best.gridHeight,
    count: standalone.length, counts: countStatuses(standalone),
  } : null;
  const gridTop = best.gridY + STANDALONE_HEADER_HEIGHT + GROUP_PADDING / 2;
  visitRows(best.used, best.separate, (task, column, y) => {
    nodes.push({ task, x: best.gridX + GROUP_PADDING + column * (NODE_WIDTH + gridGap), y: gridTop + y });
  });
  folded.forEach((draft, i) => place(draft,
    best.summaryX + (i % best.summaryCols) * (NODE_WIDTH + GROUP_GAP_X),
    best.summaryY + Math.floor(i / best.summaryCols) * rowStep,
  ));
  const expanded = packGroups(ended, available);
  const bottom = best.height ? best.height + GROUP_GAP_Y : 0;
  for (const { draft, x, y } of expanded.placed) place(draft, x, y + bottom);
  const positions = new Map<string, AtlasPosition>();
  for (const { task, x, y } of nodes) positions.set(task.id, { x, y });
  return { nodes, groups, standalone, standaloneZone, positions,
    width: Math.max(best.width, expanded.width, NODE_WIDTH),
    height: Math.max(expanded.height ? bottom + expanded.height : best.height, 148),
  };
}
