import type { SnapshotTaskSummary } from "../../api/types";
import { compareTasks } from "../../model/taskIndex";
import { MAX_STANDALONE_COLUMNS, type SpatialLayout } from "../spatialLayout";
import { NODE_HEIGHT, type AtlasNode, type AtlasPosition } from "../workAtlasLayout";
import { cardWidthFor, type AtlasCardMetrics } from "./atlasProjection";
import { atlasFitArea, densityFor, type AtlasViewportSize } from "./atlasViewport";

const GAP = 16;
// At this width the status, runtime pair and Worker still share a line.
const MIN_WIDTH = 296;
const MAX_HEIGHT = 380;

export type TileSize = "medium" | "large";

export function tileDensity(scale: number, metrics: AtlasCardMetrics) {
  const height = metrics.standardHeight * scale;
  if (scale < 0.75 || metrics.width * scale < 280) return densityFor(scale);
  if (height >= 240) return "expanded";
  return densityFor(height / NODE_HEIGHT);
}

/** Spend spare space on the cards themselves. Fit still owns the camera and
 * can shrink a large fleet below the minimum readable tile footprint. */
export function tileTasks(
  tasks: readonly SnapshotTaskSummary[],
  priorities: ReadonlyMap<string, number>,
  viewport: AtlasViewportSize,
): SpatialLayout & { metrics: AtlasCardMetrics } {
  const { width, height } = atlasFitArea(viewport.width, viewport.height);
  const count = Math.max(1, tasks.length);
  const across = Math.max(1, Math.min(MAX_STANDALONE_COLUMNS, Math.floor((width + GAP) / (MIN_WIDTH + GAP))));
  // Prefer a second row to a single thin strip on a tall, wide display.
  // Otherwise use the fewest rows that fit, then balance the last row.
  const split = count >= 4 && count <= across && height >= MAX_HEIGHT + NODE_HEIGHT + GAP;
  const rows = split ? 2 : Math.ceil(count / across);
  const columns = Math.ceil(count / rows);
  const cardWidth = Math.max(MIN_WIDTH, Math.min(640, Math.floor((width + GAP) / columns) - GAP));
  const cardHeight = Math.max(NODE_HEIGHT, Math.min(MAX_HEIGHT, Math.floor((height + GAP) / rows) - GAP));
  const ordered = [...tasks].sort((a, b) =>
    (priorities.get(a.id) ?? 0) - (priorities.get(b.id) ?? 0) || compareTasks(a, b));
  // Share spare slots across rows instead of leaving a hole or stretching a
  // lone card across an ultrawide display. Keep the reading order intact.
  const gridWidth = columns * (cardWidth + GAP) - GAP;
  const nodes: AtlasNode[] = [];
  const widths = new Map<string, number>();
  for (let row = 0; row < rows; row++) {
    const start = nodes.length;
    const length = Math.ceil((count - start) / (rows - row));
    const rowWidth = Math.min(Math.floor((gridWidth + GAP) / length) - GAP, Math.floor(cardWidth * 1.6));
    const inset = (gridWidth - (rowWidth + GAP) * length + GAP) / 2;
    for (const task of ordered.slice(start, start + length)) {
      if (rowWidth !== cardWidth) widths.set(task.id, rowWidth);
      nodes.push({ task, x: inset + (nodes.length - start) * (rowWidth + GAP), y: row * (cardHeight + GAP) });
    }
  }
  return {
    nodes, positions: new Map(nodes.map(node => [node.task.id, { x: node.x, y: node.y }])),
    groups: [], standalone: ordered, standaloneZone: null,
    width: gridWidth, height: rows * (cardHeight + GAP) - GAP,
    metrics: { width: cardWidth, widths, compactHeight: cardHeight, standardHeight: cardHeight },
  };
}

/** Include dragged tiles, without reserving space for workflow headers or paths. */
export function tileBounds(positions: ReadonlyMap<string, AtlasPosition>, metrics: AtlasCardMetrics) {
  if (!positions.size) return null;
  let minX = Infinity, minY = Infinity, maxX = -Infinity, maxY = -Infinity;
  for (const [id, { x, y }] of positions) {
    minX = Math.min(minX, x);
    minY = Math.min(minY, y);
    maxX = Math.max(maxX, x + cardWidthFor(metrics, id));
    maxY = Math.max(maxY, y);
  }
  return { minX, minY, width: maxX - minX, height: maxY - minY + metrics.standardHeight };
}
