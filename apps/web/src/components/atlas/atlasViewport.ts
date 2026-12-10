/**
 * Work Atlas viewport math.
 *
 * Pure pan/zoom/framing decisions shared by the Board controls, the pointer
 * interaction hooks, and the minimap. No React here: the same viewport size and
 * layout bounds always produce the same transform.
 */

import { NODE_HEIGHT, NODE_WIDTH } from "../workAtlasLayout";
import type {
  AtlasFramingBounds,
  AtlasPosition,
  AtlasTreeAnchor,
  AtlasView,
} from "../workAtlasLayout";
import {
  FRAME_RIGHT_GUTTER,
  atlasAxisScales,
  atlasCardMetricsFor,
} from "./atlasProjection";
import { MAX_STANDALONE_COLUMNS } from "../spatialLayout";

export const MIN_SCALE = 0.25;
export const MAX_SCALE = 1.65;
export const ZOOM_FACTOR = 1.15;
export const WHEEL_ZOOM_FACTOR = 1.12;
export const DRAG_THRESHOLD = 5;
const SNAP_STEP = 12;

const COMPACT_SCALE = 0.52;
export const MINIMAP_WIDTH = 176;
export const MINIMAP_HEIGHT = 112;

const FIT_PAD_X = 48;
/* The dock row already clears the canvas; leave room for a calm top inset. */
const FIT_PAD_TOP = 28;
/* The overview map + zoom cluster (left) and bottom status bar sit along the
   bottom edge, so a framed board clears both instead of sitting under them. */
const FIT_PAD_BOTTOM = 228;
/* Besides the normal pad, the open overview map's own width plus its inset. */
const FIT_PAD_LEFT = MINIMAP_WIDTH + 36;
/** Fit never magnifies past natural size; `0`/`+` remain the way to zoom in. */
const FIT_MAX_SCALE = 1;
/** Lowest scale auto-fit / Fit may use before card titles stop being readable. */
const READABLE_MIN_SCALE = 0.75;
/** Equal horizontal/vertical gutters between standalone grid cards. */
const STANDALONE_GAP_PX = 12;
/** Below this stage width the default frame shows one root card instead of the atlas. */
const NARROW_STAGE_WIDTH = 640;
const MOBILE_ROOT_SCALE = 1;
const MOBILE_ROOT_TOP = 56;

export const INITIAL_ATLAS_VIEW: AtlasView = { panX: 48, panY: 48, scale: 1 };

/** Safe-area bottom inset for centering `+`/`-` zoom controls inside the stage. */
export const ZOOM_SAFE_BOTTOM_INSET = 56;

/** Compute the center of the usable canvas safe-area for button/keyboard zoom. */
export function safeAreaCenter(viewport: AtlasViewportSize): AtlasPosition {
  const usableHeight = Math.max(1, viewport.height - ZOOM_SAFE_BOTTOM_INSET);
  return {
    x: viewport.width / 2,
    y: usableHeight / 2,
  };
}

export interface AtlasViewportSize {
  width: number;
  height: number;
}

export type AtlasDensity = "compact" | "regular";

/** Discrete Semantic Zoom Level of Detail tier for Atlas Task cards. */
export type AtlasLod = "macro" | "standard" | "micro";

export const LOD_MACRO_ENTER = 0.48;
export const LOD_MACRO_EXIT = 0.54;
export const LOD_MICRO_ENTER = 1.25;
export const LOD_MICRO_EXIT = 1.15;

/**
 * Resolve the discrete 3-tier LOD from viewport scale with hysteresis deadbands
 * so zooming near a boundary never flickers:
 * - `macro` ↔ `standard`: enter `< 0.48`, exit `> 0.54`
 * - `standard` ↔ `micro`: enter `> 1.25`, exit `< 1.15`
 */
export function resolveAtlasLod(
  scale: number,
  prevLod: AtlasLod = "standard",
): AtlasLod {
  if (scale < LOD_MACRO_ENTER) {
    return "macro";
  }
  if (scale > LOD_MICRO_ENTER) {
    return "micro";
  }
  if (prevLod === "macro") {
    return scale > LOD_MACRO_EXIT ? "standard" : "macro";
  }
  if (prevLod === "micro") {
    return scale < LOD_MICRO_EXIT ? "standard" : "micro";
  }
  return "standard";
}

const clampScale = (scale: number): number => Math.min(MAX_SCALE, Math.max(MIN_SCALE, scale));

export const snapToStep = (value: number): number =>
  Math.round(value / SNAP_STEP) * SNAP_STEP;

/**
 * Narrow default frame: the first tree's Root Task card sits alone, fully in
 * frame and centered horizontally. Everything else stays one `Fit` away.
 */
function mobileRootFrame(
  root: AtlasPosition,
  width: number,
  height: number,
): AtlasView {
  const inset = 16;
  const scale = Math.min(
    MOBILE_ROOT_SCALE,
    Math.max(MIN_SCALE, (width - inset * 2) / NODE_WIDTH),
    Math.max(MIN_SCALE, (height - MOBILE_ROOT_TOP - 24) / NODE_HEIGHT),
  );
  return {
    scale,
    panX: (width - NODE_WIDTH * scale) / 2 - root.x * scale,
    panY: MOBILE_ROOT_TOP - root.y * scale,
  };
}

function projectedBoundsExtent(
  bounds: AtlasFramingBounds,
  scale: number,
): { width: number; height: number } {
  const metrics = atlasCardMetricsFor(scale);
  const { scaleX, scaleY } = atlasAxisScales(scale);
  const width = Math.max(
    metrics.width,
    Math.max(0, bounds.width - NODE_WIDTH) * scaleX + metrics.width + FRAME_RIGHT_GUTTER,
  );
  const height = Math.max(
    metrics.compactHeight,
    Math.max(0, bounds.height - NODE_HEIGHT) * scaleY + metrics.standardHeight,
  );
  return { width, height };
}

function solveFitScale(
  availW: number,
  availH: number,
  bounds: AtlasFramingBounds,
  minScale: number,
  maxScale: number,
): number {
  const atMax = projectedBoundsExtent(bounds, maxScale);
  if (atMax.width <= availW && atMax.height <= availH) {
    return maxScale;
  }
  const atMin = projectedBoundsExtent(bounds, minScale);
  if (atMin.width > availW || atMin.height > availH) {
    return minScale;
  }
  let lo = minScale;
  let hi = maxScale;
  for (let i = 0; i < 16; i += 1) {
    const mid = (lo + hi) / 2;
    const ext = projectedBoundsExtent(bounds, mid);
    if (ext.width <= availW && ext.height <= availH) {
      lo = mid;
    } else {
      hi = mid;
    }
  }
  return Math.round(lo * 1000) / 1000;
}

function frameBoundsAtScale(
  width: number,
  height: number,
  bounds: AtlasFramingBounds,
  scale: number,
  padLeft: number,
  padRight: number,
  padTop: number,
  padBottom: number,
): AtlasView {
  const availW = Math.max(1, width - padLeft - padRight);
  const availH = Math.max(1, height - padTop - padBottom);
  const { scaleX, scaleY } = atlasAxisScales(scale);
  const ext = projectedBoundsExtent(bounds, scale);
  const panX =
    ext.width <= availW
      ? padLeft + (availW - ext.width) / 2 - bounds.minX * scaleX
      : padLeft - bounds.minX * scaleX;
  const panY =
    ext.height <= availH
      ? padTop + (availH - ext.height) / 2 - bounds.minY * scaleY
      : padTop - bounds.minY * scaleY;
  return { scale, panX, panY };
}

/** Whole-atlas frame used by `Fit` and `F`: dynamically fits all visible content. */
export function fitWholeAtlas(
  width: number,
  height: number,
  bounds: AtlasFramingBounds,
): AtlasView {
  const compactStage = width <= 720;
  const padLeft = compactStage ? 16 : FIT_PAD_LEFT;
  const padRight = compactStage ? 16 : FIT_PAD_X;
  const padTop = FIT_PAD_TOP;
  const padBottom = compactStage ? 124 : FIT_PAD_BOTTOM;
  const availW = Math.max(1, width - padLeft - padRight);
  const availH = Math.max(1, height - padTop - padBottom);
  const scale = solveFitScale(availW, availH, bounds, MIN_SCALE, FIT_MAX_SCALE);
  return frameBoundsAtScale(width, height, bounds, scale, padLeft, padRight, padTop, padBottom);
}

/**
 * Standalone-grid columns for a stage: enough that cards stay near natural size
 * across the available width, never so many that they shrink to thumbnails.
 *
 * Density (and readable card size) is the point, not cramming every card into
 * one frame — `Fit` is the explicit "show everything" action, so the first
 * frame is allowed to run past the fold on a long board.
 */
export function standaloneColumnsFor(count: number, width: number): number {
  if (count <= 1 || width <= 0) {
    return 1;
  }
  const availW = Math.max(NODE_WIDTH, width - (FIT_PAD_LEFT + FIT_PAD_X));
  const columns = Math.floor((availW + STANDALONE_GAP_PX) / (NODE_WIDTH + STANDALONE_GAP_PX));
  return Math.max(1, Math.min(MAX_STANDALONE_COLUMNS, columns));
}

/**
 * Smallest camera move that keeps a card clear of `keepVisibleRight` (the room
 * the Inspector occupies), never changing zoom. Cards already visible are left
 * untouched; wide cards keep their left edge when they cannot fully fit.
 */
export const revealTaskInView = (
  view: AtlasView,
  cardWorld: AtlasPosition,
  viewport: AtlasViewportSize,
  keepVisibleRight: number,
): AtlasView => {
  const { scaleX } = atlasAxisScales(view.scale);
  const cardWidth = atlasCardMetricsFor(view.scale).width;
  const left = view.panX + cardWorld.x * scaleX;
  const right = left + cardWidth;
  const limit = Math.max(cardWidth, viewport.width - keepVisibleRight);
  if (right <= limit) {
    return view;
  }
  return { ...view, panX: view.panX - (right - limit) };
};

/**
 * First frame after the stage has a size, and every automatic re-frame after a
 * filter or scope change. The caller has already laid the standalone grid out
 * for this stage (see `standaloneColumnsFor`), so a fit at the readable floor
 * shows every card. Narrow stages land on one readable root card; if the board
 * still cannot read at `READABLE_MIN_SCALE`, it keeps the readable scale and
 * lets `Fit` do the rest.
 */
export function initialAtlasView(
  width: number,
  height: number,
  bounds: AtlasFramingBounds,
  anchors: readonly AtlasTreeAnchor[],
  positions: ReadonlyMap<string, AtlasPosition>,
): AtlasView {
  if (width < NARROW_STAGE_WIDTH) {
    const first = [...anchors].sort((a, b) => a.y - b.y || a.x - b.x)[0];
    /* A flat board has no group anchor, so fall back to its top-left card. */
    const root =
      positions.get(first?.rootId ?? "") ??
      [...positions.values()].sort((a, b) => a.y - b.y || a.x - b.x)[0];
    if (root) {
      return mobileRootFrame(root, width, height);
    }
  }
  /* Readable first frame: keep initial scale at or above `READABLE_MIN_SCALE`
     so cards stay legible on first load; explicit `Fit` scales all the way
     down to `MIN_SCALE` when needed to frame large fleets. */
  const padLeft = FIT_PAD_LEFT;
  const padRight = FIT_PAD_X;
  const availW = Math.max(1, width - padLeft - padRight);
  const availH = Math.max(1, height - FIT_PAD_TOP - FIT_PAD_BOTTOM);
  const fitScale = solveFitScale(availW, availH, bounds, MIN_SCALE, FIT_MAX_SCALE);
  const scale = Math.max(READABLE_MIN_SCALE, fitScale);
  return frameBoundsAtScale(width, height, bounds, scale, padLeft, padRight, FIT_PAD_TOP, FIT_PAD_BOTTOM);
}

/** World-space bounds of every placed card, or `null` for an empty board. */
export function atlasBounds(
  positions: ReadonlyMap<string, AtlasPosition>,
): AtlasFramingBounds | null {
  if (positions.size === 0) return null;
  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  for (const position of positions.values()) {
    minX = Math.min(minX, position.x);
    minY = Math.min(minY, position.y);
    maxX = Math.max(maxX, position.x + NODE_WIDTH);
    maxY = Math.max(maxY, position.y + NODE_HEIGHT);
  }
  return { minX, minY, width: maxX - minX, height: maxY - minY };
}

/** Zoom around an arbitrary stage point, keeping that projected world point fixed. */
export function scaleAroundPoint(
  view: AtlasView,
  pointX: number,
  pointY: number,
  requestedScale: number,
): AtlasView {
  const scale = clampScale(requestedScale);
  if (scale === view.scale) return view;
  const prevScales = atlasAxisScales(view.scale);
  const nextScales = atlasAxisScales(scale);
  const worldX = (pointX - view.panX) / prevScales.scaleX;
  const worldY = (pointY - view.panY) / prevScales.scaleY;
  return {
    scale,
    panX: pointX - worldX * nextScales.scaleX,
    panY: pointY - worldY * nextScales.scaleY,
  };
}

/** Center the viewport on a world point without changing zoom. */
export function centerOnWorldPoint(
  view: AtlasView,
  worldX: number,
  worldY: number,
  viewportWidth: number,
  viewportHeight: number,
): AtlasView {
  const { scaleX, scaleY } = atlasAxisScales(view.scale);
  return {
    ...view,
    panX: viewportWidth / 2 - worldX * scaleX,
    panY: viewportHeight / 2 - worldY * scaleY,
  };
}

export const panBy = (view: AtlasView, dx: number, dy: number): AtlasView => ({
  ...view,
  panX: view.panX + dx,
  panY: view.panY + dy,
});

export const densityFor = (scale: number): AtlasDensity =>
  scale < COMPACT_SCALE ? "compact" : "regular";

/** Drags settle on the shared grid, measured from the card's base position. */
export function settleOffset(base: AtlasPosition, offset: AtlasPosition): AtlasPosition {
  return { x: snapToStep(base.x + offset.x) - base.x, y: snapToStep(base.y + offset.y) - base.y };
}

export const minimapScaleFor = (bounds: AtlasFramingBounds): number =>
  Math.min(MINIMAP_WIDTH / bounds.width, MINIMAP_HEIGHT / bounds.height, 1);

/** World rectangle currently visible through the projected stage viewport. */
export function visibleWorldRect(view: AtlasView, viewport: AtlasViewportSize): {
  x: number;
  y: number;
  width: number;
  height: number;
} {
  const { scaleX, scaleY } = atlasAxisScales(view.scale);
  return {
    x: -view.panX / scaleX,
    y: -view.panY / scaleY,
    width: viewport.width / scaleX,
    height: viewport.height / scaleY,
  };
}

/** Map a click inside the minimap body to a world point. */
export function worldPointFromMinimap(
  bounds: AtlasFramingBounds,
  minimapScale: number,
  localX: number,
  localY: number,
): AtlasPosition {
  return { x: bounds.minX + localX / minimapScale, y: bounds.minY + localY / minimapScale };
}
