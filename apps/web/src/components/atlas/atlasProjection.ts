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
import {
  FINISHED_HEIGHT,
  NODE_HEIGHT,
  NODE_HEIGHT_COMPACT,
  NODE_WIDTH,
} from "../workAtlasLayout";
import type { AtlasPosition } from "../workAtlasLayout";

const WORLD_COL_STEP = NODE_WIDTH + 12;
const WORLD_COMPACT_ROW_STEP = NODE_HEIGHT_COMPACT + 12;
const WORLD_STD_ROW_STEP = NODE_HEIGHT + 12;

type CurveStop = readonly [number, number];

const WIDTH_STOPS: readonly CurveStop[] = [
  [0.25, 100],
  [0.48, 152],
  [1.0, NODE_WIDTH],
  [1.65, 360],
];

const COMPACT_HEIGHT_STOPS: readonly CurveStop[] = [
  [0.25, 28],
  [0.48, 42],
  [0.75, 64],
  [1.0, 76],
  [1.35, 96],
  [1.65, 108],
];

const STANDARD_HEIGHT_STOPS: readonly CurveStop[] = [
  [0.25, 36],
  [0.48, 56],
  [0.75, 114],
  [1.0, NODE_HEIGHT],
  [1.35, 160],
  [1.65, 172],
];

const GAP_X_STOPS: readonly CurveStop[] = [
  [0.25, 6],
  [1.0, 12],
  [1.65, 18],
];

const GAP_Y_STOPS: readonly CurveStop[] = [
  [0.25, 6],
  [1.0, 12],
  [1.65, 16],
];

function piecewiseLerp(scale: number, stops: readonly CurveStop[]): number {
  if (scale <= stops[0][0]) return stops[0][1];
  for (let i = 1; i < stops.length; i += 1) {
    const [x0, y0] = stops[i - 1];
    const [x1, y1] = stops[i];
    if (scale <= x1) {
      const t = (scale - x0) / (x1 - x0);
      return y0 + (y1 - y0) * t;
    }
  }
  return stops[stops.length - 1][1];
}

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

/**
 * Physical 1:1 CSS pixel card dimensions as a smooth, monotonic continuous
 * function of `scale`. Independent of discrete LOD hysteresis so card widths
 * and heights never jump across LOD thresholds.
 */
export function atlasCardMetricsFor(scale: number): AtlasCardMetrics {
  return {
    width: Math.round(piecewiseLerp(scale, WIDTH_STOPS)),
    compactHeight: Math.round(piecewiseLerp(scale, COMPACT_HEIGHT_STOPS)),
    standardHeight: Math.round(piecewiseLerp(scale, STANDARD_HEIGHT_STOPS)),
  };
}

export function projectedCardHeight(
  state: TaskState,
  metrics: AtlasCardMetrics,
): number {
  if (state.kind === "execution" && state.status === "finished") return Math.min(metrics.compactHeight, FINISHED_HEIGHT);
  return isTaskTerminal(state)
    ? metrics.compactHeight
    : metrics.standardHeight;
}

/**
 * Continuous, strictly monotonic axis scales mapping world coordinates to 1:1
 * screen-space coordinates with guaranteed non-overlapping card spacing across
 * the entire zoom range (`0.25`–`1.65`).
 */
export function atlasAxisScales(scale: number): AtlasAxisScales {
  const width = piecewiseLerp(scale, WIDTH_STOPS);
  const compactHeight = piecewiseLerp(scale, COMPACT_HEIGHT_STOPS);
  const standardHeight = piecewiseLerp(scale, STANDARD_HEIGHT_STOPS);
  const gapX = piecewiseLerp(scale, GAP_X_STOPS);
  const gapY = piecewiseLerp(scale, GAP_Y_STOPS);

  return {
    scaleX: (width + gapX) / WORLD_COL_STEP,
    scaleY: Math.max(
      (compactHeight + gapY) / WORLD_COMPACT_ROW_STEP,
      (standardHeight + gapY) / WORLD_STD_ROW_STEP,
    ),
  };
}

/** Project world-space positions into 1:1 screen-space pixel coordinates. */
export function projectPositions(
  positions: ReadonlyMap<string, AtlasPosition>,
  scales: AtlasAxisScales,
): Map<string, AtlasPosition> {
  const projected = new Map<string, AtlasPosition>();
  for (const [id, pos] of positions) {
    projected.set(id, {
      x: Math.round(pos.x * scales.scaleX * 100) / 100,
      y: Math.round(pos.y * scales.scaleY * 100) / 100,
    });
  }
  return projected;
}

/** Convert a screen-space drag delta (in CSS pixels) back into world units. */
export function screenDeltaToWorld(
  dx: number,
  dy: number,
  scales: AtlasAxisScales,
): AtlasPosition {
  return {
    x: dx / scales.scaleX,
    y: dy / scales.scaleY,
  };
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
