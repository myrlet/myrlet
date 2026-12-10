import { describe, expect, it } from "vitest";

import {
  fitWholeAtlas,
  safeAreaCenter,
  scaleAroundPoint,
  visibleWorldRect,
} from "./atlasViewport";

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
});
