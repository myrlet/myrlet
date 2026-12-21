/**
 * Screen-space projection for Spatial Information-Density Zoom (Route A).
 *
 * Cards live in world coordinates `(worldX, worldY)` and project onto a 1:1
 * crisp CSS-pixel stage (`translate(panX, panY)` only — no optical CSS
 * `scale(zoom)` on card text, borders, or SVG strokes).
 *
 * Card width, height, and grid spacing are smooth, strictly monotonic
 * continuous functions of `scale` alone. Discrete LOD tiers (`macro` /
 * `standard` / `micro`) only toggle internal content visibility — never card
 * dimensions — so crossing LOD boundaries never causes layout snaps.
 */

import type { SnapshotTaskSummary, TaskState } from "../../api/types";
import { isTaskTerminal } from "../../model/taskState";
import type { SpatialGroup, StandaloneZone } from "../spatialLayout";
import { FRAME_RIGHT_GUTTER, GROUP_HEADER_HEIGHT, GROUP_PADDING, STANDALONE_HEADER_HEIGHT } from "../spatialLayout";
import { FINISHED_HEIGHT, RUNNING_HEIGHT } from "../workAtlasLayout";
import type { AtlasPosition } from "../workAtlasLayout";

export interface AtlasCardMetrics {
  readonly width: number;
  readonly widths?: ReadonlyMap<string, number>;
  readonly compactHeight: number;
  readonly standardHeight: number;
}

export function cardWidthFor(metrics: AtlasCardMetrics, id: string) {
  return metrics.widths?.get(id) ?? metrics.width;
}

export interface AtlasAxisScales {
  readonly scaleX: number;
  readonly scaleY: number;
}

export function projectedCardHeight(
  state: TaskState,
  metrics: AtlasCardMetrics,
): number {
  if (!metrics.widths && state.kind === "execution" && state.status === "running") return Math.min(metrics.standardHeight, RUNNING_HEIGHT);
  if (state.kind === "execution" && state.status === "finished") return Math.min(metrics.compactHeight, FINISHED_HEIGHT);
  return isTaskTerminal(state)
    ? metrics.compactHeight
    : metrics.standardHeight;
}

export interface ProjectedSpatialFrames {
  readonly groups: SpatialGroup[];
  readonly standaloneZone: StandaloneZone | null;
  readonly width: number;
  readonly height: number;
}

/**
 * Recompute group frames and the standalone zone container from projected
 * 1:1 card bounding boxes, including a right-side gutter for loopback arcs.
 */
export function projectSpatialFrames(
  groups: readonly SpatialGroup[],
  standalone: readonly SnapshotTaskSummary[],
  standaloneZone: StandaloneZone | null,
  projectedPositions: ReadonlyMap<string, AtlasPosition>,
  metrics: AtlasCardMetrics,
): ProjectedSpatialFrames {
  let maxRight = 0;
  let maxBottom = 0;

  const projectedGroups: SpatialGroup[] = groups.map((group) => {
    let minX = Infinity;
    let minY = Infinity;
    let right = -Infinity;
    let bottom = -Infinity;
    for (const task of group.tasks) {
      const pos = projectedPositions.get(task.id);
      if (!pos) continue;
      const h = projectedCardHeight(task, metrics);
      minX = Math.min(minX, pos.x);
      minY = Math.min(minY, pos.y);
      right = Math.max(right, pos.x + metrics.width);
      bottom = Math.max(bottom, pos.y + h);
    }
    if (!Number.isFinite(minX)) {
      maxRight = Math.max(maxRight, group.x + group.width);
      maxBottom = Math.max(maxBottom, group.y + group.height);
      return group;
    }
    const x = minX - GROUP_PADDING;
    const y = minY - GROUP_HEADER_HEIGHT - GROUP_PADDING;
    /* Only reserve the loopback gutter when this group actually routes a
       dependency arc; otherwise the frame hugs its occupied columns. */
    const gutter = group.tasks.some(task => {
      const target = projectedPositions.get(task.id);
      return target && [...task.dependencies.map((dependency) => dependency.taskId), task.sourceTaskId].some(id => {
        const source = id ? projectedPositions.get(id) : null;
        return source && source.x >= target.x;
      });
    })
      ? FRAME_RIGHT_GUTTER
      : 0;
    const width = right - minX + GROUP_PADDING * 2 + gutter;
    const height = bottom - minY + GROUP_HEADER_HEIGHT + GROUP_PADDING * 2;
    maxRight = Math.max(maxRight, x + width);
    maxBottom = Math.max(maxBottom, y + height);
    return { ...group, x, y, width, height };
  });

  let projectedStandalone: StandaloneZone | null = null;
  if (standaloneZone !== null && standalone.length > 0) {
    let minX = Infinity;
    let minY = Infinity;
    let right = -Infinity;
    let bottom = -Infinity;
    for (const task of standalone) {
      const pos = projectedPositions.get(task.id);
      if (!pos) continue;
      const h = projectedCardHeight(task, metrics);
      minX = Math.min(minX, pos.x);
      minY = Math.min(minY, pos.y);
      right = Math.max(right, pos.x + metrics.width);
      bottom = Math.max(bottom, pos.y + h);
    }
    if (Number.isFinite(minX)) {
      const x = minX - GROUP_PADDING;
      const y = minY - STANDALONE_HEADER_HEIGHT - GROUP_PADDING;
      const width = right - minX + GROUP_PADDING * 2;
      const height = bottom - minY + STANDALONE_HEADER_HEIGHT + GROUP_PADDING * 2;
      maxRight = Math.max(maxRight, x + width);
      maxBottom = Math.max(maxBottom, y + height);
      projectedStandalone = { ...standaloneZone, x, y, width, height };
    }
  }

  for (const pos of projectedPositions.values()) {
    maxRight = Math.max(maxRight, pos.x + metrics.width + FRAME_RIGHT_GUTTER);
    maxBottom = Math.max(maxBottom, pos.y + metrics.standardHeight + GROUP_PADDING);
  }

  return {
    groups: projectedGroups,
    standaloneZone: projectedStandalone,
    width: Math.max(1, Math.ceil(maxRight + 48)),
    height: Math.max(1, Math.ceil(maxBottom + 48)),
  };
}
