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
import { MAX_STANDALONE_COLUMNS } from "../spatialLayout";

export const MIN_SCALE = 0.25;
export const MAX_SCALE = 1.65;
// Predictable button stops; wheel and pinch remain continuous.
const ZOOM_STOPS = [.05, .1, .15, .2, MIN_SCALE, .3, .35, .4, .45, .5, .55, .65, .75, .9, 1, 1.15, 1.3, 1.5, MAX_SCALE];
export function stepZoom(scale: number, direction: 1 | -1) {
  if (direction === 1) return ZOOM_STOPS.find(stop => stop > scale) ?? MAX_SCALE;
  for (let i = ZOOM_STOPS.length - 1; i >= 0; i--) if (ZOOM_STOPS[i] < scale) return ZOOM_STOPS[i];
  return scale;
}
const WHEEL_ZOOM_FACTOR = 1.12;
export const DRAG_THRESHOLD = 5;
const SNAP_STEP = 12;

const COMPACT_SCALE = 0.55;
export const MINIMAP_WIDTH = 176;
export const MINIMAP_HEIGHT = 112;
/** Inset that keeps minimap cards and the viewport rectangle off the frame. */
export const MINIMAP_PADDING = 4;

/**
 * Clearance between framed content and the stage edge. The split Workbench is a
 * flex sibling, so the measured stage already excludes it; reserving its width
 * again would double-subtract and strand the board off-centre. Twenty pixels is
 * the visible breathing room around cards and the floating canvas pill.
 */
export const ATLAS_EDGE_CLEARANCE = 20;

const FIT_PAD_X = ATLAS_EDGE_CLEARANCE;
/* The compact bottom-left pill and the top chrome already clear the stage. */
const FIT_PAD_TOP = ATLAS_EDGE_CLEARANCE;
const FIT_PAD_BOTTOM = 62;
const FIT_PAD_LEFT = ATLAS_EDGE_CLEARANCE;
/** Fit never magnifies past natural size; `0`/`+` remain the way to zoom in. */
const FIT_MAX_SCALE = 1;
export const SUMMARY_THRESHOLD = 0.75;
const READING_SCALE = 0.85;
/**
 * Manual zoom-out after a small Fit normally stops at 5%. Explicit Fit can
 * go lower to show the whole board, but zoom-out must never increase scale.
 */
export const MIN_FIT_SCALE = 0.05;
/** Equal horizontal/vertical gutters between standalone grid cards. */
const STANDALONE_GAP_PX = 12;
/** Prefer one readable card over a miniature overview on narrow stages. */
export const NARROW_STAGE_WIDTH = 800;
const MOBILE_ROOT_SCALE = 1;
const MOBILE_ROOT_TOP = 56;

export const INITIAL_ATLAS_VIEW: AtlasView = { panX: 48, panY: 48, scale: 1 };

/** Safe-area bottom inset for centering `+`/`-` zoom controls inside the stage. */
const ZOOM_SAFE_BOTTOM_INSET = 56;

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

/** Viewport density returned by `densityFor`; TaskCard-only `detail` lives on its prop type. */
export type AtlasDensity = "compact" | "regular" | "expanded";

export const minimumZoom = (scale: number) =>
  scale < MIN_SCALE ? Math.min(scale, MIN_FIT_SCALE) : MIN_SCALE;

// One 100px wheel notch retains the old step. Fractional trackpad samples
// compose to the same zoom regardless of how the browser splits a gesture.
export const wheelZoomFactor = (pixels: number) => WHEEL_ZOOM_FACTOR ** (-pixels / 100);

const snapToStep = (value: number): number =>
  Math.round(value / SNAP_STEP) * SNAP_STEP;

function topLeft<T extends AtlasPosition>(points: Iterable<T>): T | undefined {
  let first: T | undefined;
  for (const point of points) {
    if (!first || point.y < first.y || (point.y === first.y && point.x < first.x)) first = point;
  }
  return first;
}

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

export function atlasFitArea(width: number, height: number) {
  const compactStage = width <= 720;
  const padLeft = compactStage ? 12 : FIT_PAD_LEFT;
  const padRight = FIT_PAD_X;
  const padTop = FIT_PAD_TOP;
  const padBottom = compactStage ? 84 : FIT_PAD_BOTTOM;
  const availW = Math.max(1, width - padLeft - padRight);
  const availH = Math.max(1, height - padTop - padBottom);
  return { width: availW, height: availH, padLeft, padRight, padTop, padBottom };
}

/** Layout scoring needs only the scale, not a camera for every candidate. */
export function atlasFitScale(area: AtlasViewportSize, width: number, height: number): number {
  return Math.min(FIT_MAX_SCALE, area.width / Math.max(1, width), area.height / Math.max(1, height));
}

function fitInArea(area: ReturnType<typeof atlasFitArea>, bounds: AtlasFramingBounds): AtlasView {
  const scale = atlasFitScale(area, bounds.width, bounds.height);
  return {
    scale,
    panX: area.padLeft + area.width / 2 - (bounds.minX + bounds.width / 2) * scale,
    panY: area.padTop + area.height / 2 - (bounds.minY + bounds.height / 2) * scale,
  };
}

/** Explicit Fit contains the entire frame, including headers and gutters. */
export function fitWholeAtlas(width: number, height: number, bounds: AtlasFramingBounds): AtlasView {
  return fitInArea(atlasFitArea(width, height), bounds);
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
 * First frame after the stage has a size, and every automatic re-frame after a
 * filter, scope, or load change. The caller has already laid the standalone
 * grid out for this stage (see `standaloneColumnsFor`).
 *
 * Keep the whole board when it fits legibly. On a larger board favor the
 * matching work, retaining as much surrounding context as the stage allows.
 */
export function initialAtlasView(
  width: number,
  height: number,
  bounds: AtlasFramingBounds,
  anchors: readonly AtlasTreeAnchor[],
  positions: ReadonlyMap<string, AtlasPosition>,
  focus?: AtlasPosition,
): AtlasView {
  if (width <= NARROW_STAGE_WIDTH) {
    /* A flat board has no group anchor, so fall back to its top-left card. */
    const root = positions.get(topLeft(anchors)?.rootId ?? "") ?? topLeft(positions.values());
    if (root) {
      return mobileRootFrame(root, width, height);
    }
  }
  const area = atlasFitArea(width, height);
  const fit = fitInArea(area, bounds);
  // A short graph can use a little more of a wide stage without switching
  // density. Keep explicit Fit centered and leave the tile layout at 1:1.
  if (fit.scale >= SUMMARY_THRESHOLD && bounds.height * fit.scale < area.height * 0.62) {
    const scale = focus && fit.scale === 1 && area.width >= bounds.width * 1.25 ? 1.125 : fit.scale;
    const inset = focus ? Math.min(56, (area.height - bounds.height * scale) * 0.1) : 0;
    return {
      scale,
      panX: area.padLeft + (area.width - bounds.width * scale) / 2 - bounds.minX * scale,
      panY: area.padTop + inset - bounds.minY * scale,
    };
  }
  // Keep near-fit graphs clear of both docks. Only larger boards need a
  // reading frame centered on the priority card instead of a tiny overview.
  if (!focus || fit.scale >= 0.5) return fit;
  const scale = Math.min(READING_SCALE, area.width / NODE_WIDTH, area.height / NODE_HEIGHT);
  if (scale <= fit.scale) return fit;
  // Center the board where it fits; otherwise stop at the outer board edges.
  const pan = (size: number, extent: number, center: number) => {
    const slack = size - extent * scale;
    return slack >= 0 ? slack / 2 : Math.min(0, Math.max(slack, size / 2 - center * scale));
  };
  return {
    scale,
    panX: area.padLeft - bounds.minX * scale + pan(area.width, bounds.width, focus.x - bounds.minX + NODE_WIDTH / 2),
    panY: area.padTop - bounds.minY * scale + pan(area.height, bounds.height, focus.y - bounds.minY + NODE_HEIGHT / 2),
  };
}

/** Zoom around an arbitrary stage point, keeping that world point fixed. */
export function scaleAroundPoint(
  view: AtlasView,
  pointX: number,
  pointY: number,
  requestedScale: number,
): AtlasView {
  const scale = Math.min(MAX_SCALE, Math.max(minimumZoom(view.scale), requestedScale));
  if (scale === view.scale) return view;
  const worldX = (pointX - view.panX) / view.scale;
  const worldY = (pointY - view.panY) / view.scale;
  return {
    scale,
    panX: pointX - worldX * scale,
    panY: pointY - worldY * scale,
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
  return {
    ...view,
    panX: viewportWidth / 2 - worldX * view.scale,
    panY: viewportHeight / 2 - worldY * view.scale,
  };
}

export const panBy = (view: AtlasView, dx: number, dy: number): AtlasView => ({
  ...view,
  panX: view.panX + dx,
  panY: view.panY + dy,
});

type Box = Pick<DOMRect, "left" | "right" | "top" | "bottom">;

/** Reveal the card when it fits, otherwise its focused control. All bounds are screen pixels. */
export function focusPan(area: Box, card: Box, control: Box, map?: Box) {
  const top = area.top + 8;
  const bottom = area.bottom - 8;
  const rect = card.bottom - card.top > bottom - top ? control : card;
  const dx = Math.max(area.left + 8 - rect.left, Math.min(0, area.right - 8 - rect.right));
  const dy = Math.max(top - rect.top, Math.min(0, bottom - rect.bottom));
  if (map && rect.left + dx < map.right + 8 && rect.bottom + dy > map.top - 8) {
    const beside = map.right + 8 - rect.left;
    if (rect.right + beside <= area.right - 8) return { dx: beside, dy };
    return { dx, dy: Math.max(top - rect.top, map.top - 8 - rect.bottom) };
  }
  return { dx, dy };
}

/**
 * Nudge a camera so at least a clearance-wide slice of the board stays on
 * screen. Used after a stage resize (for example an expanded History ledger)
 * so a shrinking stage cannot strand every card outside the viewport. It never
 * changes zoom and never fights a camera whose content is still visible.
 */
export function clampViewToBounds(
  view: AtlasView,
  bounds: AtlasFramingBounds,
  viewport: AtlasViewportSize,
  clearance: number = ATLAS_EDGE_CLEARANCE,
): AtlasView {
  // Clamp in stage pixels. When the stage is smaller than both clearances,
  // the trailing edge still gets the first correction.
  function clampAxis(pan: number, min: number, extent: number, size: number) {
    const start = pan + min * view.scale;
    const end = start + extent * view.scale;
    if (end < clearance) return pan + (clearance - end);
    if (start > size - clearance) return pan - (start - (size - clearance));
    return pan;
  }
  const panX = clampAxis(view.panX, bounds.minX, bounds.width, viewport.width);
  const panY = clampAxis(view.panY, bounds.minY, bounds.height, viewport.height);
  return panX === view.panX && panY === view.panY ? view : { ...view, panX, panY };
}

export const densityFor = (scale: number): AtlasDensity =>
  scale < COMPACT_SCALE ? "compact" : scale <= 1.15 ? "regular" : "expanded";

/** Drags settle on the shared grid, measured from the card's base position. */
export function settleOffset(base: AtlasPosition, offset: AtlasPosition): AtlasPosition {
  return { x: snapToStep(base.x + offset.x) - base.x, y: snapToStep(base.y + offset.y) - base.y };
}

const minimapArea = {
  width: MINIMAP_WIDTH - MINIMAP_PADDING * 2,
  height: MINIMAP_HEIGHT - MINIMAP_PADDING * 2,
};

export const minimapScaleFor = (bounds: AtlasFramingBounds): number =>
  Math.max(0.0001, atlasFitScale(minimapArea, bounds.width, bounds.height));

/** World rectangle currently visible through the stage viewport. */
export function visibleWorldRect(view: AtlasView, viewport: AtlasViewportSize, rightInset = 0): {
  x: number;
  y: number;
  width: number;
  height: number;
} {
  return {
    x: -view.panX / view.scale,
    y: -view.panY / view.scale,
    width: Math.max(0, viewport.width - rightInset) / view.scale,
    height: viewport.height / view.scale,
  };
}

/** Include panned-off edges, even when the whole graph could fit at this zoom. */
export function extendsBeyondView(bounds: AtlasFramingBounds, view: ReturnType<typeof visibleWorldRect>) {
  return bounds.minX < view.x || bounds.minY < view.y ||
    bounds.minX + bounds.width > view.x + view.width || bounds.minY + bounds.height > view.y + view.height;
}

function minimapOffset(size: number, extent: number, scale: number) {
  return (size - extent * scale) / 2;
}

function minimapCoordinate(value: number, min: number, origin: number, scale: number) {
  return origin + (value - min) * scale;
}

/** Map a world point into minimap-local pixels, inside the padded body. */
export function minimapPointFor(
  bounds: AtlasFramingBounds,
  minimapScale: number,
  point: AtlasPosition,
): AtlasPosition {
  return {
    x: minimapCoordinate(point.x, bounds.minX, minimapOffset(MINIMAP_WIDTH, bounds.width, minimapScale), minimapScale),
    y: minimapCoordinate(point.y, bounds.minY, minimapOffset(MINIMAP_HEIGHT, bounds.height, minimapScale), minimapScale),
  };
}

/**
 * Project a world-space viewport rectangle onto the minimap, clamped to the
 * padded body so a stage larger than the framed set cannot hide the map.
 */
export function minimapRectFor(
  bounds: AtlasFramingBounds,
  minimapScale: number,
  worldRect: { x: number; y: number; width: number; height: number },
): { left: number; top: number; width: number; height: number } {
  const originX = minimapOffset(MINIMAP_WIDTH, bounds.width, minimapScale);
  const originY = minimapOffset(MINIMAP_HEIGHT, bounds.height, minimapScale);
  const maxX = MINIMAP_WIDTH - MINIMAP_PADDING;
  const maxY = MINIMAP_HEIGHT - MINIMAP_PADDING;
  const x = minimapCoordinate(worldRect.x, bounds.minX, originX, minimapScale);
  const y = minimapCoordinate(worldRect.y, bounds.minY, originY, minimapScale);
  const left = Math.max(MINIMAP_PADDING, Math.min(maxX - 2, x));
  const top = Math.max(MINIMAP_PADDING, Math.min(maxY - 2, y));
  const right = Math.min(maxX, minimapCoordinate(worldRect.x + worldRect.width, bounds.minX, originX, minimapScale));
  const bottom = Math.min(maxY, minimapCoordinate(worldRect.y + worldRect.height, bounds.minY, originY, minimapScale));
  return { left, top, width: Math.max(2, right - left), height: Math.max(2, bottom - top) };
}

/** Map a click inside the minimap body to a world point. */
export function worldPointFromMinimap(
  bounds: AtlasFramingBounds,
  minimapScale: number,
  localX: number,
  localY: number,
): AtlasPosition {
  return {
    x: bounds.minX + (localX - minimapOffset(MINIMAP_WIDTH, bounds.width, minimapScale)) / minimapScale,
    y: bounds.minY + (localY - minimapOffset(MINIMAP_HEIGHT, bounds.height, minimapScale)) / minimapScale,
  };
}
