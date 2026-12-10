import { describe, expect, it } from "vitest";

import {
  LOD_MACRO_ENTER,
  LOD_MACRO_EXIT,
  LOD_MICRO_ENTER,
  LOD_MICRO_EXIT,
  resolveAtlasLod,
} from "./atlasViewport";

describe("resolveAtlasLod hysteresis", () => {
  it("enters macro below 0.48 and stays macro until strictly above 0.54", () => {
    expect(resolveAtlasLod(0.75, "standard")).toBe("standard");
    expect(resolveAtlasLod(LOD_MACRO_ENTER, "standard")).toBe("standard");
    expect(resolveAtlasLod(0.47, "standard")).toBe("macro");

    // Oscillating inside the 0.48..0.54 deadband stays macro.
    expect(resolveAtlasLod(0.48, "macro")).toBe("macro");
    expect(resolveAtlasLod(0.51, "macro")).toBe("macro");
    expect(resolveAtlasLod(LOD_MACRO_EXIT, "macro")).toBe("macro");

    // Crossing above 0.54 returns to standard, and dipping back to 0.50 stays standard.
    expect(resolveAtlasLod(0.55, "macro")).toBe("standard");
    expect(resolveAtlasLod(0.50, "standard")).toBe("standard");
  });

  it("enters micro above 1.25 and stays micro until strictly below 1.15", () => {
    expect(resolveAtlasLod(1.0, "standard")).toBe("standard");
    expect(resolveAtlasLod(LOD_MICRO_ENTER, "standard")).toBe("standard");
    expect(resolveAtlasLod(1.26, "standard")).toBe("micro");

    // Oscillating inside the 1.15..1.25 deadband stays micro.
    expect(resolveAtlasLod(1.25, "micro")).toBe("micro");
    expect(resolveAtlasLod(1.20, "micro")).toBe("micro");
    expect(resolveAtlasLod(LOD_MICRO_EXIT, "micro")).toBe("micro");

    // Crossing below 1.15 returns to standard, and rising back to 1.20 stays standard.
    expect(resolveAtlasLod(1.14, "micro")).toBe("standard");
    expect(resolveAtlasLod(1.20, "standard")).toBe("standard");
  });

  it("jumps directly between macro and micro on programmatic zoom jumps", () => {
    expect(resolveAtlasLod(1.35, "macro")).toBe("micro");
    expect(resolveAtlasLod(0.35, "micro")).toBe("macro");
  });
});
