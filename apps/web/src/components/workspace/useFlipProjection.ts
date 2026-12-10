/**
 * FLIP (First–Last–Invert–Play) shared-element morphing between the
 * `Topology` canvas and `Worker Slots` swimlanes.
 *
 * Captures screen bounding rects of every visible `[data-task-id]` card before
 * a projection swap, waits for the new grid and camera to settle, then plays a
 * transient Web Animation for every card that exists in both projections.
 *
 * The animation is additive: it adds one translate/scale delta on top of the
 * card's React-owned `transform` and fills `none`. It never writes an inline
 * transform, so a layout update during playback composes with the motion and
 * the resting position is always the current React value. The delta is
 * expressed in the target's local coordinates, so a zoomed world (parent
 * `scale`) moves by the correct screen distance. Under
 * `prefers-reduced-motion: reduce`, it skips all transforms cleanly.
 */

import { useCallback, useLayoutEffect, useRef } from "react";
import type { RefObject } from "react";

import type { WorkspaceProjection } from "../../model/workspaceMode";

const FLIP_DURATION_MS = 340;
const FLIP_EASING = "cubic-bezier(0.22, 1, 0.36, 1)";
const FLIP_ANIMATION_ID = "myrlet-projection-flip";
export interface RectSnapshot {
  readonly left: number;
  readonly top: number;
  readonly width: number;
  readonly height: number;
}

export function prefersReducedMotion(): boolean {
  return (
    typeof window !== "undefined" &&
    typeof window.matchMedia === "function" &&
    window.matchMedia("(prefers-reduced-motion: reduce)").matches
  );
}

export function captureTaskCardRects(root: HTMLElement | null): Map<string, RectSnapshot> {
  const rects = new Map<string, RectSnapshot>();
  if (!root || prefersReducedMotion()) return rects;
  for (const el of root.querySelectorAll<HTMLElement>("[data-task-id]")) {
    const id = el.dataset.taskId;
    const rect = el.getBoundingClientRect();
    if (id && rect.width > 0 && rect.height > 0) rects.set(id, rect);
  }
  return rects;
}

/**
 * Cumulative scale of the card's ancestors. React only ever translates the
 * card itself, so rendered width over layout width is the camera/world zoom the
 * screen-space displacement must be divided by.
 */
function worldScale(el: HTMLElement, rect: RectSnapshot): number {
  return el.offsetWidth > 0 ? rect.width / el.offsetWidth : 1;
}

function cancelFlipAnimations(el: HTMLElement): void {
  if (typeof el.getAnimations !== "function") return;
  for (const animation of el.getAnimations()) {
    if (animation.id === FLIP_ANIMATION_ID) animation.cancel();
  }
}

/**
 * Invert and play FLIP transforms for every `[data-task-id]` element in `root`
 * that also existed in `firstRects`. Returns the count of morphed elements.
 *
 * The card is translated and scaled around its top-left, then the additive
 * delta animates back to identity. The underlying React transform is never
 * touched, and `fill: "none"` removes the transient transform at the end.
 */
export function playFlipMorph(
  root: HTMLElement | null,
  firstRects: ReadonlyMap<string, RectSnapshot>,
): number {
  if (!root || firstRects.size === 0 || prefersReducedMotion()) {
    return 0;
  }

  const targets: {
    el: HTMLElement;
    dx: number;
    dy: number;
    sx: number;
    sy: number;
  }[] = [];

  const elements = root.querySelectorAll<HTMLElement>("[data-task-id]");
  for (const el of elements) {
    const id = el.getAttribute("data-task-id");
    if (!id) continue;
    const first = firstRects.get(id);
    if (!first) continue;
    cancelFlipAnimations(el);
    const last = el.getBoundingClientRect();
    if (last.width <= 0 || last.height <= 0) continue;

    const screenDx = first.left - last.left;
    const screenDy = first.top - last.top;
    const sx = first.width / last.width;
    const sy = first.height / last.height;
    if (
      Math.abs(screenDx) < 1 &&
      Math.abs(screenDy) < 1 &&
      Math.abs(sx - 1) < 0.01 &&
      Math.abs(sy - 1) < 0.01
    ) {
      continue;
    }

    const scale = worldScale(el, last);
    targets.push({ el, dx: screenDx / scale, dy: screenDy / scale, sx, sy });
  }

  let morphed = 0;
  for (const { el, dx, dy, sx, sy } of targets) {
    // A browser without WAAPI simply keeps its resting position; never fall
    // back to writing an inline transform that a later render cannot reclaim.
    if (typeof el.animate !== "function") continue;
    el.animate(
      [
        {
          transform: `translate3d(${dx}px, ${dy}px, 0) scale(${sx}, ${sy})`,
          transformOrigin: "0 0",
        },
        { transform: "translate3d(0px, 0px, 0) scale(1, 1)", transformOrigin: "0 0" },
      ],
      {
        id: FLIP_ANIMATION_ID,
        duration: FLIP_DURATION_MS,
        easing: FLIP_EASING,
        composite: "add",
        fill: "none",
      },
    );
    morphed += 1;
  }

  return morphed;
}

/**
 * Coordinates FLIP morphing across `projection` changes on `containerRef`.
 * Call `prepareFlip()` right before changing `projection`.
 */
export function useFlipProjection(
  containerRef: RefObject<HTMLElement | null>,
  projection: WorkspaceProjection,
): { prepareFlip: () => void } {
  const pendingRectsRef = useRef<Map<string, RectSnapshot>>(new Map());

  const prepareFlip = useCallback(() => {
    pendingRectsRef.current = captureTaskCardRects(containerRef.current);
  }, [containerRef]);

  useLayoutEffect(() => {
    const captured = pendingRectsRef.current;
    if (captured.size === 0) return;
    pendingRectsRef.current = new Map();
    // Atlas measures its columns and camera in layout effects. Their nested
    // commit completes before this first frame, so its destination is final.
    const frame = requestAnimationFrame(() => playFlipMorph(containerRef.current, captured));
    return () => cancelAnimationFrame(frame);
  }, [containerRef, projection]);

  return { prepareFlip };
}
