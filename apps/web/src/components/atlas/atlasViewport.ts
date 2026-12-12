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
export const ZOOM_FACTOR = 1.15;
export const WHEEL_ZOOM_FACTOR = 1.12;
export const DRAG_THRESHOLD = 5;
const SNAP_STEP = 12;

const COMPACT_SCALE = 0.52;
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
const FIT_PAD_BOTTOM = 72;
const FIT_PAD_LEFT = ATLAS_EDGE_CLEARANCE;
/** Fit never magnifies past natural size; `0`/`+` remain the way to zoom in. */
const FIT_MAX_SCALE = 1;
/**
 * Fit may go below the manual-zoom floor so every laid-out bound stays visible
 * on a very large fleet. Manual zoom still clamps at `MIN_SCALE`.
 */
export const MIN_FIT_SCALE = 0.05;
/** Equal horizontal/vertical gutters between standalone grid cards. */
const STANDALONE_GAP_PX = 12;
/** Below this stage width the default frame shows one root card instead of the atlas. */
export const NARROW_STAGE_WIDTH = 640;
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

/** Macro-only lightweight LOD tier for Atlas Task cards (fixed geometry per status). */
export type AtlasLod = "macro" | "standard";

export const LOD_MACRO_ENTER = 0.48;
export const LOD_MACRO_EXIT = 0.54;

/**
 * Resolve the discrete Macro-only LOD from viewport scale with hysteresis so
 * zooming near the 48%–54% boundary never flickers:
 * - Enter `macro` when `scale < 0.48`
 * - Return to `standard` when `scale > 0.54`
 */
export function resolveAtlasLod(
  scale: number,
  prevLod: AtlasLod = "standard",
): AtlasLod {
  if (scale < LOD_MACRO_ENTER) {
    return "macro";
  }
  if (prevLod === "macro") {
    return scale > LOD_MACRO_EXIT ? "standard" : "macro";
  }
  return "standard";
}

const clampScale = (scale: number, currentScale: number): number => {
  /* A Fit that had to go below the manual floor must stay zoomable: otherwise
     the next `−` would clamp upward and appear to zoom in. */
  const floor = currentScale < MIN_SCALE ? MIN_FIT_SCALE : MIN_SCALE;
  return Math.min(MAX_SCALE, Math.max(floor, scale));
};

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

function solveFitScale(
  availW: number,
  availH: number,
  bounds: AtlasFramingBounds,
  minScale: number,
  maxScale: number,
): number {
  const safeW = Math.max(NODE_WIDTH, bounds.width);
  const safeH = Math.max(NODE_HEIGHT, bounds.height);
  const raw = Math.min(availW / safeW, availH / safeH);
  return Math.min(maxScale, Math.max(minScale, raw));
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
  const scaledW = (bounds.width) * scale;
  const scaledH = bounds.height * scale;
  const panX =
    scaledW <= availW
      ? padLeft + (availW - scaledW) / 2 - bounds.minX * scale
      : padLeft - bounds.minX * scale;
  const panY =
    scaledH <= availH
      ? padTop + (availH - scaledH) / 2 - bounds.minY * scale
      : padTop - bounds.minY * scale;
  return { scale, panX, panY };
}

/** Whole-atlas frame used by `Fit` and `F`: dynamically fits all visible content. */
export function fitWholeAtlas(
  width: number,
  height: number,
  bounds: AtlasFramingBounds,
): AtlasView {
  const compactStage = width <= 720;
  const padLeft = compactStage ? 12 : FIT_PAD_LEFT;
  const padRight = FIT_PAD_X;
  const padTop = FIT_PAD_TOP;
  const padBottom = compactStage ? 84 : FIT_PAD_BOTTOM;
  const availW = Math.max(1, width - padLeft - padRight);
  const availH = Math.max(1, height - padTop - padBottom);
  /* Fit is the explicit "show everything" action. It may dip below the manual
     zoom floor when the only way to contain every bound is a very small scale. */
  const scale = solveFitScale(availW, availH, bounds, MIN_FIT_SCALE, FIT_MAX_SCALE);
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
  const left = view.panX + cardWorld.x * view.scale;
  const right = left + NODE_WIDTH * view.scale;
  const limit = Math.max(NODE_WIDTH * view.scale, viewport.width - keepVisibleRight);
  if (right <= limit) {
    return view;
  }
  return { ...view, panX: view.panX - (right - limit) };
};

/**
 * First frame after the stage has a size, and every automatic re-frame after a
 * filter, scope, or load change. The caller has already laid the standalone
 * grid out for this stage (see `standaloneColumnsFor`).
 *
 * The frame shows every bound even when that requires zooming below the manual
 * floor; readable manual zoom stays the operator's explicit choice. Narrow
 * stages still land on one root card because a whole board there is illegible.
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
  return fitWholeAtlas(width, height, bounds);
}

/** Zoom around an arbitrary stage point, keeping that world point fixed. */
export function scaleAroundPoint(
  view: AtlasView,
  pointX: number,
  pointY: number,
  requestedScale: number,
): AtlasView {
  const scale = clampScale(requestedScale, view.scale);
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
  const left = view.panX + bounds.minX * view.scale;
  const top = view.panY + bounds.minY * view.scale;
  const right = left + bounds.width * view.scale;
  const bottom = top + bounds.height * view.scale;
  let panX = view.panX;
  let panY = view.panY;
  if (right < clearance) {
    panX += clearance - right;
  } else if (left > viewport.width - clearance) {
    panX -= left - (viewport.width - clearance);
  }
  if (bottom < clearance) {
    panY += clearance - bottom;
  } else if (top > viewport.height - clearance) {
    panY -= top - (viewport.height - clearance);
  }
  return panX === view.panX && panY === view.panY ? view : { ...view, panX, panY };
}

export const densityFor = (scale: number): AtlasDensity =>
  scale < COMPACT_SCALE ? "compact" : "regular";

/** Drags settle on the shared grid, measured from the card's base position. */
export function settleOffset(base: AtlasPosition, offset: AtlasPosition): AtlasPosition {
  return { x: snapToStep(base.x + offset.x) - base.x, y: snapToStep(base.y + offset.y) - base.y };
}

export const minimapScaleFor = (bounds: AtlasFramingBounds): number =>
  Math.max(
    0.0001,
    Math.min(
      (MINIMAP_WIDTH - MINIMAP_PADDING * 2) / Math.max(1, bounds.width),
      (MINIMAP_HEIGHT - MINIMAP_PADDING * 2) / Math.max(1, bounds.height),
      1,
    ),
  );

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

function minimapOrigin(bounds: AtlasFramingBounds, scale: number): AtlasPosition {
  return {
    x: (MINIMAP_WIDTH - bounds.width * scale) / 2,
    y: (MINIMAP_HEIGHT - bounds.height * scale) / 2,
  };
}

/** Map a world point into minimap-local pixels, inside the padded body. */
export function minimapPointFor(
  bounds: AtlasFramingBounds,
  minimapScale: number,
  point: AtlasPosition,
): AtlasPosition {
  const origin = minimapOrigin(bounds, minimapScale);
  return {
    x: origin.x + (point.x - bounds.minX) * minimapScale,
    y: origin.y + (point.y - bounds.minY) * minimapScale,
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
  const origin = minimapOrigin(bounds, minimapScale);
  const min = MINIMAP_PADDING;
  const maxX = MINIMAP_WIDTH - MINIMAP_PADDING;
  const maxY = MINIMAP_HEIGHT - MINIMAP_PADDING;
  const left = Math.max(min, Math.min(maxX - 2, origin.x + (worldRect.x - bounds.minX) * minimapScale));
  const top = Math.max(min, Math.min(maxY - 2, origin.y + (worldRect.y - bounds.minY) * minimapScale));
  const right = Math.max(
    left,
    Math.min(maxX, origin.x + (worldRect.x + worldRect.width - bounds.minX) * minimapScale),
  );
  const bottom = Math.max(
    top,
    Math.min(maxY, origin.y + (worldRect.y + worldRect.height - bounds.minY) * minimapScale),
  );
  return { left, top, width: Math.max(2, right - left), height: Math.max(2, bottom - top) };
}

/** Map a click inside the minimap body to a world point. */
export function worldPointFromMinimap(
  bounds: AtlasFramingBounds,
  minimapScale: number,
  localX: number,
  localY: number,
): AtlasPosition {
  const origin = minimapOrigin(bounds, minimapScale);
  return {
    x: bounds.minX + (localX - origin.x) / minimapScale,
    y: bounds.minY + (localY - origin.y) / minimapScale,
  };
}
