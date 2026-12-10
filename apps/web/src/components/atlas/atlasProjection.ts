/**
 * Screen-space projection for Spatial Information-Density Zoom (Route A).
 *
 * Cards live in world coordinates `(worldX, worldY)` and project onto a 1:1
 * crisp CSS-pixel stage (`translate(panX, panY)` only — no optical CSS
 * `scale(zoom)` on card text, borders, or SVG strokes).
 *
 * Card width/height adapt per LOD tier (`macro` / `standard` / `micro`) while
 * axis projection scales guarantee collision-free grid spacing at every zoom.
 */

import type { SnapshotTaskSummary, TaskStatus } from "../../api/types";
import type { SpatialGroup, StandaloneZone } from "../spatialLayout";
import { GROUP_HEADER_HEIGHT, GROUP_PADDING, STANDALONE_HEADER_HEIGHT } from "../spatialLayout";
import {
  NODE_HEIGHT,
  NODE_HEIGHT_COMPACT,
  NODE_WIDTH,
} from "../workAtlasLayout";
import type { AtlasPosition } from "../workAtlasLayout";
import type { AtlasLod } from "./atlasViewport";

const WORLD_COL_STEP = NODE_WIDTH + 12;
const WORLD_COMPACT_ROW_STEP = NODE_HEIGHT_COMPACT + 12;
const WORLD_STD_ROW_STEP = NODE_HEIGHT + 12;

/** Minimum crisp gap between adjacent projected cards (in CSS pixels). */
const MIN_GAP_X = 18;
const MIN_GAP_Y = 14;
/** Extra right-side gutter inside group/standalone frames for loopback arcs. */
const FRAME_RIGHT_GUTTER = 44;

export interface AtlasCardMetrics {
  readonly width: number;
  readonly compactHeight: number;
  readonly standardHeight: number;
}

export interface AtlasAxisScales {
  readonly scaleX: number;
  readonly scaleY: number;
}

/**
 * Physical 1:1 CSS pixel card dimensions for the active LOD tier and zoom.
 * Typography stays crisp (~11.5px–13.5px) while physical card room expands
 * in Micro and compacts in Macro.
 */
export function atlasCardMetricsFor(lod: AtlasLod, scale: number): AtlasCardMetrics {
  if (lod === "macro") {
    return {
      width: 192,
      compactHeight: 44,
      standardHeight: 56,
    };
  }
  if (lod === "micro") {
    const t = Math.min(1, Math.max(0, (scale - 1.25) / 0.35));
    return {
      width: Math.round(336 + t * 24),
      compactHeight: 142,
      standardHeight: 176,
    };
  }
  /* Standard tier (~0.50–1.25): smoothly adapts width between 232px (Fit 75%) and 264px (100%+). */
  const t = Math.min(1, Math.max(0, (scale - 0.7) / 0.35));
  return {
    width: Math.round(232 + t * 32),
    compactHeight: 84,
    standardHeight: 148,
  };
}

export function projectedCardHeight(
  status: TaskStatus,
  metrics: AtlasCardMetrics,
): number {
  return status === "finished" || status === "cancelled"
    ? metrics.compactHeight
    : metrics.standardHeight;
}

/**
 * Effective axis scales for projecting world positions to crisp screen-space
 * coordinates without card overlap at any zoom level.
 */
export function atlasAxisScales(
  scale: number,
  metrics: AtlasCardMetrics,
): AtlasAxisScales {
  const minScaleX = (metrics.width + MIN_GAP_X) / WORLD_COL_STEP;
  const minScaleY = Math.max(
    (metrics.compactHeight + MIN_GAP_Y) / WORLD_COMPACT_ROW_STEP,
    (metrics.standardHeight + MIN_GAP_Y) / WORLD_STD_ROW_STEP,
  );
  return {
    scaleX: Math.max(scale, minScaleX),
    scaleY: Math.max(scale, minScaleY),
  };
}

/** Project world card positions into 1:1 CSS-pixel stage coordinates. */
export function projectPositions(
  positions: ReadonlyMap<string, AtlasPosition>,
  scales: AtlasAxisScales,
): Map<string, AtlasPosition> {
  const projected = new Map<string, AtlasPosition>();
  for (const [id, pos] of positions) {
    projected.set(id, {
      x: Math.round(pos.x * scales.scaleX),
      y: Math.round(pos.y * scales.scaleY),
    });
  }
  return projected;
}

/** Convert a screen-space drag delta back into world-coordinate offset delta. */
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

/** Recompute group and standalone frame bounds directly from projected card rects. */
export function projectSpatialFrames(
  groups: readonly SpatialGroup[],
  standalone: readonly SnapshotTaskSummary[],
  standaloneZone: StandaloneZone | null,
  projectedPositions: ReadonlyMap<string, AtlasPosition>,
  metrics: AtlasCardMetrics,
): {
  readonly groups: SpatialGroup[];
  readonly standaloneZone: StandaloneZone | null;
  readonly width: number;
  readonly height: number;
} {
  let maxRight = metrics.width;
  let maxBottom = metrics.standardHeight;

  const projectedGroups = groups.map((group) => {
    const placed = group.tasks
      .map((task) => {
        const pos = projectedPositions.get(task.id);
        return pos ? { pos, height: projectedCardHeight(task.status, metrics) } : null;
      })
      .filter((entry): entry is { pos: AtlasPosition; height: number } => entry !== null);
    if (placed.length === 0) return group;
    const minX = Math.min(...placed.map((entry) => entry.pos.x));
    const minY = Math.min(...placed.map((entry) => entry.pos.y));
    const maxX = Math.max(...placed.map((entry) => entry.pos.x + metrics.width));
    const maxY = Math.max(...placed.map((entry) => entry.pos.y + entry.height));
    const x = minX - GROUP_PADDING;
    const y = minY - GROUP_HEADER_HEIGHT - GROUP_PADDING / 2;
    const width = maxX - minX + GROUP_PADDING * 2 + FRAME_RIGHT_GUTTER;
    const height = maxY - minY + GROUP_HEADER_HEIGHT + GROUP_PADDING * 1.5;
    maxRight = Math.max(maxRight, x + width);
    maxBottom = Math.max(maxBottom, y + height);
    return { ...group, x, y, width, height };
  });

  let projectedStandalone: StandaloneZone | null = standaloneZone;
  if (standaloneZone !== null && standalone.length > 0) {
    const placed = standalone
      .map((task) => {
        const pos = projectedPositions.get(task.id);
        return pos ? { pos, height: projectedCardHeight(task.status, metrics) } : null;
      })
      .filter((entry): entry is { pos: AtlasPosition; height: number } => entry !== null);
    if (placed.length > 0) {
      const minX = Math.min(...placed.map((entry) => entry.pos.x));
      const minY = Math.min(...placed.map((entry) => entry.pos.y));
      const maxX = Math.max(...placed.map((entry) => entry.pos.x + metrics.width));
      const maxY = Math.max(...placed.map((entry) => entry.pos.y + entry.height));
      const x = minX - GROUP_PADDING;
      const y = minY - STANDALONE_HEADER_HEIGHT - GROUP_PADDING / 2;
      const width = maxX - minX + GROUP_PADDING * 2 + FRAME_RIGHT_GUTTER;
      const height = maxY - minY + STANDALONE_HEADER_HEIGHT + GROUP_PADDING * 1.5;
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
    width: Math.max(1, Math.round(maxRight)),
    height: Math.max(1, Math.round(maxBottom)),
  };
}
