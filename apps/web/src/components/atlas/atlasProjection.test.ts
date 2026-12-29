// @vitest-environment node

import { describe, expect, it } from "vitest";

import {
  ATLAS_EDGE_CLEARANCE,
  MIN_FIT_SCALE,
  MINIMAP_HEIGHT,
  MINIMAP_PADDING,
  MINIMAP_WIDTH,
  extendsBeyondView,
  fitWholeAtlas,
  focusPan,
  initialAtlasView,
  minimapPointFor,
  minimapRectFor,
  minimapScaleFor,
  safeAreaCenter,
  scaleAroundPoint,
  visibleWorldRect,
  worldPointFromMinimap,
} from "./atlasViewport";

describe("keyboard focus with History open", () => {
  const phone = { left: 0, top: 96, right: 390, bottom: 262 };
  const card = { left: 12, top: 68, right: 378, bottom: 276 };

  it("keeps the status at the top of an oversized card and reveals nested actions independently", () => {
    expect(focusPan(phone, card, card)).toEqual({ dx: 0, dy: 36 });
    const zoom = { left: 308, top: 267, right: 336, bottom: 295 };
    expect(focusPan(phone, card, zoom)).toEqual({ dx: 0, dy: -41 });
    expect(focusPan(phone, card, { ...zoom, top: 200, bottom: 228 })).toEqual({ dx: 0, dy: 0 });
  });

  it("clears the map to the right on a short stage or above it on a narrow one", () => {
    const map = { left: 8, top: 436, right: 202, bottom: 730 };
    const target = { left: 35, top: 302, right: 355, bottom: 462 };
    const area = { ...phone, bottom: 738 };
    expect(focusPan(area, target, target, map)).toEqual({ dx: 0, dy: -34 });
    expect(focusPan({ ...area, right: 768 }, target, target, map)).toEqual({ dx: 175, dy: 0 });
  });
});

describe("Atlas viewport anchor, dynamic Fit, and minimap sync", () => {
  it("pins the viewport safe-area anchor point across zoom-out and zoom-in steps with zero drift", () => {
    const viewport = { width: 1280, height: 800 };
    const anchor = safeAreaCenter(viewport);
    const startView = { panX: 120, panY: 64, scale: 0.75 };
    const anchorWorldX = (anchor.x - startView.panX) / startView.scale;
    const anchorWorldY = (anchor.y - startView.panY) / startView.scale;

    let view = startView;
    for (const targetScale of [0.57, 0.49, 0.43, 0.37, 0.32, 0.49, 0.75, 1.14, 1.31, 1.51, 0.49]) {
      view = scaleAroundPoint(view, anchor.x, anchor.y, targetScale);
      const screenX = view.panX + anchorWorldX * view.scale;
      const screenY = view.panY + anchorWorldY * view.scale;
      expect(screenX).toBeCloseTo(anchor.x, 4);
      expect(screenY).toBeCloseTo(anchor.y, 4);
    }
  });

  it("keeps visibleWorldRect 1:1 synced with screen coordinates at every zoom", () => {
    const viewport = { width: 1440, height: 900 };
    for (const scale of [0.25, 0.32, 0.43, 0.75, 1.0, 1.51]) {
      const view = { panX: -140, panY: 48, scale };
      const rect = visibleWorldRect(view, viewport);
      expect(view.panX + rect.x * scale).toBeCloseTo(0, 5);
      expect(view.panY + rect.y * scale).toBeCloseTo(0, 5);
      expect(view.panX + (rect.x + rect.width) * scale).toBeCloseTo(viewport.width, 5);
      expect(view.panY + (rect.y + rect.height) * scale).toBeCloseTo(viewport.height, 5);
    }
  });

  it("dynamically fits large fleets below 75% instead of clamping Fit to 75%", () => {
    const largeFleetBounds = { minX: 0, minY: 0, width: 840, height: 1720 };
    const fitted = fitWholeAtlas(1440, 900, largeFleetBounds);
    expect(fitted.scale).toBeLessThan(0.75);
    expect(fitted.scale).toBeGreaterThanOrEqual(0.25);
  });

  it("keeps zooming out from a below-floor Fit instead of snapping upward", () => {
    const view = { panX: 0, panY: 0, scale: 0.17 };
    const zoomedOut = scaleAroundPoint(view, 100, 100, 0.14);
    expect(zoomedOut.scale).toBeLessThanOrEqual(view.scale);
    expect(zoomedOut.scale).toBeGreaterThanOrEqual(MIN_FIT_SCALE);
  });

  it("frames the measured stage with one shared clearance", () => {
    const bounds = { minX: 40, minY: 30, width: 900, height: 520 };
    const view = fitWholeAtlas(760, 700, bounds);
    const left = view.panX + bounds.minX * view.scale;
    const right = left + bounds.width * view.scale;
    expect(left).toBeGreaterThanOrEqual(ATLAS_EDGE_CLEARANCE - 0.001);
    expect(right).toBeLessThanOrEqual(760 - ATLAS_EDGE_CLEARANCE + 0.001);
  });

  it("keeps a sparse first frame near the top chrome instead of vertically floating it", () => {
    const bounds = { minX: 0, minY: 0, width: 640, height: 260 };
    const view = initialAtlasView(1440, 900, bounds, [], new Map());
    expect(view.panY).toBe(20);
    expect(view.scale).toBe(1);
  });

  it("frames a sparse graph with its real priority anchor without changing explicit Fit", () => {
    const bounds = { minX: -96, minY: 42, width: 1040, height: 238 };
    const focus = { x: 0, y: 88 };
    const view = initialAtlasView(1440, 900, bounds, [], new Map([["active", focus]]), focus);
    const top = view.panY + bounds.minY * view.scale;
    expect(top).toBeGreaterThanOrEqual(ATLAS_EDGE_CLEARANCE);
    expect(top).toBeLessThan(100);
    expect(view.scale).toBeGreaterThan(1);
    expect(view.scale).toBeLessThanOrEqual(1.15);
    expect(view.panX + (bounds.minX + bounds.width / 2) * view.scale).toBeCloseTo(720);
    const fit = fitWholeAtlas(1440, 900, bounds);
    expect(fit.scale).toBe(1);
    expect(fit.panY).toBeGreaterThan(view.panY);
  });

  it("fits above the open History dock and shares the measured safe area with the minimap at 115%", () => {
    const viewport = { width: 1440, height: 900 - 48 - 240 };
    const bounds = { minX: -100, minY: -200, width: 1600, height: 1400 };
    const fit = fitWholeAtlas(viewport.width, viewport.height, bounds);
    expect(fit.panY + bounds.minY * fit.scale).toBeGreaterThanOrEqual(20);
    expect(fit.panY + (bounds.minY + bounds.height) * fit.scale).toBeLessThan(viewport.height - 20);
    const visible = visibleWorldRect({ scale: 1.15, panX: -115, panY: -230 }, viewport, 20);
    expect(visible.y).toBeCloseTo(200);
    expect(visible.width).toBeCloseTo((viewport.width - 20) / 1.15);
    const mapScale = minimapScaleFor(bounds);
    const rect = minimapRectFor(bounds, mapScale, visible);
    expect(rect.height).toBeCloseTo(viewport.height / 1.15 * mapScale);
  });

  it("shows every bound even when Fit must go below the manual zoom floor", () => {
    const huge = { minX: 0, minY: 0, width: 6000, height: 4000 };
    const view = fitWholeAtlas(1200, 800, huge);
    expect(view.scale).toBeLessThan(0.25);
    expect(view.scale).toBeGreaterThanOrEqual(MIN_FIT_SCALE);
    expect(view.panX + huge.width * view.scale).toBeLessThanOrEqual(1200);
    expect(view.panY + huge.height * view.scale).toBeLessThanOrEqual(800);
  });
});

describe("minimap math at high zoom", () => {
  it("projects cards and the viewport into the padded minimap and back", () => {
    const bounds = { minX: -120, minY: 40, width: 1600, height: 900 };
    const scale = minimapScaleFor(bounds);
    const point = { x: 220, y: 300 };
    const local = minimapPointFor(bounds, scale, point);
    const world = worldPointFromMinimap(bounds, scale, local.x, local.y);
    expect(world.x).toBeCloseTo(point.x, 6);
    expect(world.y).toBeCloseTo(point.y, 6);
    expect(local.x).toBeGreaterThanOrEqual(MINIMAP_PADDING);
    expect(local.y).toBeGreaterThanOrEqual(MINIMAP_PADDING);

    /* At 115% the visible world rect is smaller than the board; its minimap
       rectangle must still sit inside the padded body. */
    const view = { panX: -200, panY: -150, scale: 1.15 };
    const rect = minimapRectFor(bounds, scale, visibleWorldRect(view, { width: 1000, height: 700 }));
    expect(rect.left).toBeGreaterThanOrEqual(MINIMAP_PADDING);
    expect(rect.top).toBeGreaterThanOrEqual(MINIMAP_PADDING);
    expect(rect.left + rect.width).toBeLessThanOrEqual(MINIMAP_WIDTH - MINIMAP_PADDING);
    expect(rect.top + rect.height).toBeLessThanOrEqual(MINIMAP_HEIGHT - MINIMAP_PADDING);
  });
});

it("offers the map only when the full graph exceeds a visible edge", () => {
  const bounds = { minX: -120, minY: 20, width: 720, height: 320 };
  const view = { x: -120, y: 20, width: 720, height: 320 };
  expect(extendsBeyondView(bounds, view)).toBe(false);
  for (const delta of [{ x: -119 }, { y: 21 }, { width: 719 }, { height: 319 }]) {
    expect(extendsBeyondView(bounds, { ...view, ...delta })).toBe(true);
  }
});
