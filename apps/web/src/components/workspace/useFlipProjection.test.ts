import { afterEach, describe, expect, it, vi } from "vitest";

import {
  captureTaskCardRects,
  playFlipMorph,
} from "./useFlipProjection";

function mockMotionPreference(reduced: boolean): void {
  vi.spyOn(window, "matchMedia").mockImplementation((query) => ({
    matches: reduced && query === "(prefers-reduced-motion: reduce)",
    media: query,
    onchange: null,
    addListener: vi.fn(),
    removeListener: vi.fn(),
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
    dispatchEvent: vi.fn(),
  }));
}

function installAnimate(el: HTMLElement) {
  const animate = vi.fn(
    (_keyframes: Keyframe[], _options?: KeyframeAnimationOptions) =>
      ({ id: "myrlet-projection-flip", cancel: vi.fn() }) as unknown as Animation,
  );
  Object.defineProperty(el, "animate", { configurable: true, value: animate });
  return animate;
}

function makeCard(
  id: string,
  rect: () => DOMRect,
  layoutWidth = 264,
): HTMLElement {
  const card = document.createElement("div");
  card.setAttribute("data-task-id", id);
  card.getBoundingClientRect = rect;
  Object.defineProperty(card, "offsetWidth", {
    configurable: true,
    value: layoutWidth,
  });
  return card;
}

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("useFlipProjection helpers", () => {
  it("gracefully no-ops under prefers-reduced-motion: reduce", () => {
    mockMotionPreference(true);

    const root = document.createElement("div");
    const card = makeCard("t_1", () => new DOMRect(10, 20, 200, 100));
    const animate = installAnimate(card);
    root.appendChild(card);

    const first = new Map([["t_1", { left: 100, top: 200, width: 200, height: 100 }]]);
    expect(captureTaskCardRects(root).size).toBe(0);
    expect(playFlipMorph(root, first)).toBe(0);
    expect(animate).not.toHaveBeenCalled();
  });

  it("plays an additive transient transform and leaves the React transform alone", () => {
    mockMotionPreference(false);

    const root = document.createElement("div");
    const card = makeCard("t_morph", () => new DOMRect(300, 120, 264, 140));
    card.style.transform = "translate3d(12px, 34px, 0)";
    const animate = installAnimate(card);
    root.appendChild(card);

    const first = new Map([["t_morph", { left: 20, top: 40, width: 264, height: 140 }]]);
    expect(playFlipMorph(root, first)).toBe(1);
    expect(animate).toHaveBeenCalledTimes(1);

    const [frames, options] = animate.mock.calls[0]!;
    expect(frames?.[0]).toMatchObject({
      transform: "translate3d(-280px, -80px, 0) scale(1, 1)",
      transformOrigin: "0 0",
    });
    expect(frames?.[1]).toMatchObject({
      transform: "translate3d(0px, 0px, 0) scale(1, 1)",
      transformOrigin: "0 0",
    });
    expect(options).toMatchObject({
      duration: 340,
      easing: "cubic-bezier(0.22, 1, 0.36, 1)",
      composite: "add",
      fill: "none",
    });

    // No inline transform, origin, transition, or cleanup state is written.
    expect(card.style.transform).toBe("translate3d(12px, 34px, 0)");
    expect(card.style.transformOrigin).toBe("");
    expect(card.style.transition).toBe("");
    expect(card.hasAttribute("data-flipping")).toBe(false);
  });

  it("keeps a React-owned position update that lands during playback", () => {
    mockMotionPreference(false);

    const root = document.createElement("div");
    const card = makeCard("t_live", () => new DOMRect(300, 120, 264, 140));
    card.style.transform = "translate3d(12px, 34px, 0)";
    const animate = installAnimate(card);
    root.appendChild(card);

    const first = new Map([["t_live", { left: 20, top: 40, width: 264, height: 140 }]]);
    playFlipMorph(root, first);

    // A Snapshot/layout update re-renders the card while the morph is running.
    card.style.transform = "translate3d(64px, 96px, 0)";

    // The additive animation composes with the new base transform, and no
    // cleanup callback or fill write can restore the captured one.
    expect(card.style.transform).toBe("translate3d(64px, 96px, 0)");
    expect(animate.mock.calls[0]?.[1]).toMatchObject({
      composite: "add",
      fill: "none",
    });
  });

  it("converts screen displacement into the zoomed world's local units", () => {
    mockMotionPreference(false);

    const root = document.createElement("div");
    // Rendered at 264px wide while the card lays out at 132px: a 2x camera.
    const card = makeCard("t_zoom", () => new DOMRect(300, 120, 264, 140), 132);
    const animate = installAnimate(card);
    root.appendChild(card);

    const first = new Map([["t_zoom", { left: 20, top: 40, width: 264, height: 140 }]]);
    expect(playFlipMorph(root, first)).toBe(1);

    const [frames] = animate.mock.calls[0]!;
    expect(frames?.[0]).toMatchObject({
      transform: "translate3d(-140px, -40px, 0) scale(1, 1)",
    });
  });
});
