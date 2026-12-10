import { describe, expect, it } from "vitest";

import {
  atlasAxisScales,
  atlasCardMetricsFor,
  projectPositions,
  screenDeltaToWorld,
} from "./atlasProjection";
import { NODE_HEIGHT_COMPACT, NODE_WIDTH } from "../workAtlasLayout";

describe("atlasProjection (Route A screen-space crisp cards)", () => {
  it("compacts card dimensions in Macro and expands them in Micro", () => {
    const macro = atlasCardMetricsFor("macro", 0.35);
    const stdFit = atlasCardMetricsFor("standard", 0.75);
    const std100 = atlasCardMetricsFor("standard", 1.0);
    const micro = atlasCardMetricsFor("micro", 1.4);

    expect(macro.width).toBeLessThan(stdFit.width);
    expect(stdFit.width).toBeLessThan(std100.width);
    expect(std100.width).toBeLessThan(micro.width);

    expect(macro.compactHeight).toBeLessThan(std100.compactHeight);
    expect(std100.compactHeight).toBeLessThan(micro.compactHeight);
  });

  it("guarantees non-overlapping projected grid cells at every zoom tier", () => {
    const world = new Map([
      ["a", { x: 0, y: 0 }],
      ["b", { x: NODE_WIDTH + 12, y: 0 }],
      ["c", { x: 0, y: NODE_HEIGHT_COMPACT + 12 }],
    ]);

    for (const [lod, scale] of [
      ["macro", 0.35],
      ["standard", 0.75],
      ["standard", 1.0],
      ["micro", 1.35],
      ["micro", 1.55],
    ] as const) {
      const metrics = atlasCardMetricsFor(lod, scale);
      const scales = atlasAxisScales(scale, metrics);
      const projected = projectPositions(world, scales);

      const a = projected.get("a")!;
      const b = projected.get("b")!;
      const c = projected.get("c")!;

      expect(b.x - (a.x + metrics.width)).toBeGreaterThanOrEqual(16);
      expect(c.y - (a.y + metrics.compactHeight)).toBeGreaterThanOrEqual(12);
    }
  });

  it("converts screen drag deltas back to world coordinates accurately", () => {
    const metrics = atlasCardMetricsFor("micro", 1.5);
    const scales = atlasAxisScales(1.5, metrics);
    const worldDelta = screenDeltaToWorld(150, 90, scales);
    expect(worldDelta.x * scales.scaleX).toBeCloseTo(150, 5);
    expect(worldDelta.y * scales.scaleY).toBeCloseTo(90, 5);
  });
});
