import { describe, expect, it, vi } from "vitest";

import { captureTaskCardRects, playFlipMorph } from "./useFlipProjection";

describe("useFlipProjection helpers", () => {
  it("gracefully no-ops under prefers-reduced-motion: reduce", () => {
    const matchMediaSpy = vi.spyOn(window, "matchMedia").mockImplementation((query) => ({
      matches: query === "(prefers-reduced-motion: reduce)",
      media: query,
      onchange: null,
      addListener: vi.fn(),
      removeListener: vi.fn(),
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      dispatchEvent: vi.fn(),
    }));

    const root = document.createElement("div");
    const card = document.createElement("div");
    card.setAttribute("data-task-id", "t_1");
    card.getBoundingClientRect = () =>
      ({ left: 10, top: 20, width: 200, height: 100, right: 210, bottom: 120, x: 10, y: 20, toJSON: () => ({}) });
    root.appendChild(card);

    expect(captureTaskCardRects(root).size).toBe(0);
    expect(
      playFlipMorph(root, new Map([["t_1", { left: 100, top: 200, width: 200, height: 100 }]])),
    ).toBe(0);

    matchMediaSpy.mockRestore();
  });

  it("captures and plays FLIP transforms when motion is allowed", () => {
    const matchMediaSpy = vi.spyOn(window, "matchMedia").mockImplementation((query) => ({
      matches: false,
      media: query,
      onchange: null,
      addListener: vi.fn(),
      removeListener: vi.fn(),
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      dispatchEvent: vi.fn(),
    }));

    const root = document.createElement("div");
    const card = document.createElement("div");
    card.setAttribute("data-task-id", "t_morph");
    card.getBoundingClientRect = () =>
      ({ left: 300, top: 120, width: 264, height: 140, right: 564, bottom: 260, x: 300, y: 120, toJSON: () => ({}) });
    root.appendChild(card);

    const first = new Map([["t_morph", { left: 20, top: 40, width: 264, height: 140 }]]);
    const count = playFlipMorph(root, first);
    expect(count).toBe(1);
    expect(card.getAttribute("data-flipping")).toBe("true");
    expect(card.style.transition).toContain("340ms");

    matchMediaSpy.mockRestore();
  });
});
