import { describe, expect, it } from "vitest";

import {
  LOD_MACRO_ENTER,
  LOD_MACRO_EXIT,
  resolveAtlasLod,
} from "./atlasViewport";

describe("resolveAtlasLod Macro-only hysteresis", () => {
  it("enters macro below 0.48 and stays macro until strictly above 0.54", () => {
    expect(resolveAtlasLod(0.75, "standard")).toBe("standard");
    expect(resolveAtlasLod(LOD_MACRO_ENTER, "standard")).toBe("standard");
    expect(resolveAtlasLod(0.47, "standard")).toBe("macro");

    // Oscillating inside the 0.48..0.54 deadband stays macro (no flicker).
    expect(resolveAtlasLod(0.48, "macro")).toBe("macro");
    expect(resolveAtlasLod(0.51, "macro")).toBe("macro");
    expect(resolveAtlasLod(LOD_MACRO_EXIT, "macro")).toBe("macro");

    // Crossing above 0.54 returns to standard and stays standard inside deadband.
    expect(resolveAtlasLod(0.55, "macro")).toBe("standard");
    expect(resolveAtlasLod(0.51, "standard")).toBe("standard");
  });

  it("stays standard above 1.0 (fixed card geometry without Micro tier)", () => {
    expect(resolveAtlasLod(1.0, "standard")).toBe("standard");
    expect(resolveAtlasLod(1.35, "standard")).toBe("standard");
    expect(resolveAtlasLod(1.65, "macro")).toBe("standard");
  });
});
