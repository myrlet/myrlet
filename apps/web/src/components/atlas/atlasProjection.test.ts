import { describe, expect, it } from "vitest";

import {
  atlasAxisScales,
  atlasCardMetricsFor,
  projectPositions,
  screenDeltaToWorld,
} from "./atlasProjection";
import {
  fitWholeAtlas,
  safeAreaCenter,
  scaleAroundPoint,
  visibleWorldRect,
} from "./atlasViewport";
import { NODE_HEIGHT_COMPACT, NODE_WIDTH } from "../workAtlasLayout";

describe("atlasProjection (Route A continuous screen-space zoom)", () => {
  it("scales card dimensions strictly monotonically with zero Macro freeze and zero LOD jumps", () => {
    const samples = [0.25, 0.32, 0.37, 0.43, 0.48, 0.54, 0.75, 1.0, 1.15, 1.25, 1.35, 1.51, 1.65];
    for (let i = 1; i < samples.length; i += 1) {
      const prev = atlasCardMetricsFor(samples[i - 1]);
      const curr = atlasCardMetricsFor(samples[i]);
      expect(curr.width).toBeGreaterThan(prev.width);
      expect(curr.compactHeight).toBeGreaterThan(prev.compactHeight);
      expect(curr.standardHeight).toBeGreaterThan(prev.standardHeight);

      const prevScales = atlasAxisScales(samples[i - 1]);
      const currScales = atlasAxisScales(samples[i]);
      expect(currScales.scaleX).toBeGreaterThan(prevScales.scaleX);
      expect(currScales.scaleY).toBeGreaterThan(prevScales.scaleY);
    }

    // No sudden jump across LOD thresholds (48%, 54%, 115%, 125%)
    for (const boundary of [0.48, 0.54, 1.15, 1.25]) {
      const below = atlasCardMetricsFor(boundary - 0.005);
      const above = atlasCardMetricsFor(boundary + 0.005);
      expect(Math.abs(above.width - below.width)).toBeLessThanOrEqual(4);
      expect(Math.abs(above.compactHeight - below.compactHeight)).toBeLessThanOrEqual(3);
    }
  });

  it("guarantees non-overlapping projected grid cells at every zoom tier", () => {
    const world = new Map([
      ["a", { x: 0, y: 0 }],
      ["b", { x: NODE_WIDTH + 12, y: 0 }],
      ["c", { x: 0, y: NODE_HEIGHT_COMPACT + 12 }],
    ]);

    for (const scale of [0.25, 0.32, 0.43, 0.75, 1.0, 1.35, 1.55]) {
      const metrics = atlasCardMetricsFor(scale);
      const scales = atlasAxisScales(scale);
      const projected = projectPositions(world, scales);

      const a = projected.get("a")!;
      const b = projected.get("b")!;
      const c = projected.get("c")!;

      expect(b.x - (a.x + metrics.width)).toBeGreaterThanOrEqual(5);
      expect(c.y - (a.y + metrics.compactHeight)).toBeGreaterThanOrEqual(5);
    }
  });

  it("pins the viewport safe-area anchor point across zoom-out and zoom-in steps with zero drift", () => {
    const viewport = { width: 1280, height: 800 };
    const anchor = safeAreaCenter(viewport);
    const startView = { panX: 120, panY: 64, scale: 0.75 };
    const startScales = atlasAxisScales(startView.scale);
    const anchorWorldX = (anchor.x - startView.panX) / startScales.scaleX;
    const anchorWorldY = (anchor.y - startView.panY) / startScales.scaleY;

    let view = startView;
    for (const targetScale of [0.57, 0.49, 0.43, 0.37, 0.32, 0.49, 0.75, 1.14, 1.31, 1.51, 0.49]) {
      view = scaleAroundPoint(view, anchor.x, anchor.y, targetScale);
      const scales = atlasAxisScales(view.scale);
      const screenX = view.panX + anchorWorldX * scales.scaleX;
      const screenY = view.panY + anchorWorldY * scales.scaleY;
      expect(screenX).toBeCloseTo(anchor.x, 4);
      expect(screenY).toBeCloseTo(anchor.y, 4);
    }
  });

  it("keeps visibleWorldRect 1:1 synced with projected screen coordinates at every zoom", () => {
    const viewport = { width: 1440, height: 900 };
    for (const scale of [0.25, 0.32, 0.43, 0.75, 1.0, 1.51]) {
      const view = { panX: -140, panY: 48, scale };
      const rect = visibleWorldRect(view, viewport);
      const scales = atlasAxisScales(scale);
      expect(view.panX + rect.x * scales.scaleX).toBeCloseTo(0, 5);
      expect(view.panY + rect.y * scales.scaleY).toBeCloseTo(0, 5);
      expect(view.panX + (rect.x + rect.width) * scales.scaleX).toBeCloseTo(viewport.width, 5);
      expect(view.panY + (rect.y + rect.height) * scales.scaleY).toBeCloseTo(viewport.height, 5);
    }
  });

  it("dynamically fits large fleets below 75% instead of clamping Fit to 75%", () => {
    // 64 compact tasks in 3 columns -> 22 rows (~1720 world height)
    const largeFleetBounds = { minX: 0, minY: 0, width: 840, height: 1720 };
    const fitted = fitWholeAtlas(1440, 900, largeFleetBounds);
    expect(fitted.scale).toBeLessThan(0.75);
    expect(fitted.scale).toBeGreaterThanOrEqual(0.25);
  });

  it("converts screen drag deltas back to world coordinates accurately", () => {
    const scales = atlasAxisScales(1.5);
    const worldDelta = screenDeltaToWorld(150, 90, scales);
    expect(worldDelta.x * scales.scaleX).toBeCloseTo(150, 5);
    expect(worldDelta.y * scales.scaleY).toBeCloseTo(90, 5);
  });
});
