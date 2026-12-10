/**
 * FLIP (First–Last–Invert–Play) shared-element morphing between the
 * `Topology` canvas and `Worker Slots` swimlanes.
 *
 * Captures bounding rects of all visible `[data-task-id]` cards before a
 * projection swap, then inverts and plays matching cards smoothly into their
 * new positions over `340ms cubic-bezier(0.22, 1, 0.36, 1)`. Under
 * `prefers-reduced-motion: reduce`, skips all transforms cleanly.
 */

import { useCallback, useLayoutEffect, useRef } from "react";
import type { RefObject } from "react";

import type { WorkspaceProjection } from "../../model/workspaceMode";

const FLIP_DURATION_MS = 340;
const FLIP_EASING = "cubic-bezier(0.22, 1, 0.36, 1)";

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

/** Capture screen bounding rects of every visible `[data-task-id]` card inside `root`. */
export function captureTaskCardRects(root: HTMLElement | null): Map<string, RectSnapshot> {
  const rects = new Map<string, RectSnapshot>();
  if (!root || prefersReducedMotion()) {
    return rects;
  }
  const elements = root.querySelectorAll<HTMLElement>("[data-task-id]");
  for (const el of elements) {
    const id = el.getAttribute("data-task-id");
    if (!id) continue;
    const r = el.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) continue;
    rects.set(id, { left: r.left, top: r.top, width: r.width, height: r.height });
  }
  return rects;
}

/**
 * Invert and play FLIP transforms for every `[data-task-id]` element in `root`
 * that also existed in `firstRects`. Returns the count of morphed elements.
 */
export function playFlipMorph(
  root: HTMLElement | null,
  firstRects: ReadonlyMap<string, RectSnapshot>,
): number {
  if (!root || firstRects.size === 0 || prefersReducedMotion()) {
    return 0;
  }

  const elements = root.querySelectorAll<HTMLElement>("[data-task-id]");
  const targets: {
    el: HTMLElement;
    baseTransform: string;
    dx: number;
    dy: number;
    sx: number;
    sy: number;
  }[] = [];

  for (const el of elements) {
    const id = el.getAttribute("data-task-id");
    if (!id) continue;
    const first = firstRects.get(id);
    if (!first) continue;
    const last = el.getBoundingClientRect();
    if (last.width <= 0 || last.height <= 0) continue;
    const dx = first.left - last.left;
    const dy = first.top - last.top;
    const sx = first.width / last.width;
    const sy = first.height / last.height;
    if (Math.abs(dx) < 1 && Math.abs(dy) < 1 && Math.abs(sx - 1) < 0.01 && Math.abs(sy - 1) < 0.01) {
      continue;
    }
    targets.push({ el, baseTransform: el.style.transform, dx, dy, sx, sy });
  }

  if (targets.length === 0) {
    return 0;
  }

  // Invert immediately (preserving any existing world-position transform like translate3d)
  for (const { el, baseTransform, dx, dy, sx, sy } of targets) {
    el.style.transformOrigin = "top left";
    el.style.transition = "none";
    const delta = `translate3d(${dx}px, ${dy}px, 0) scale(${sx}, ${sy})`;
    el.style.transform = baseTransform ? `${delta} ${baseTransform}` : delta;
    el.setAttribute("data-flipping", "true");
  }

  // Force one layout flush so the inverted start state commits
  void root.offsetWidth;

  // Play back to the element's natural baseTransform
  for (const { el, baseTransform } of targets) {
    el.style.transition = `transform ${FLIP_DURATION_MS}ms ${FLIP_EASING}`;
    el.style.transform = baseTransform || "none";
    const cleanup = (): void => {
      el.style.transition = "";
      el.style.transform = baseTransform;
      el.style.transformOrigin = "";
      el.removeAttribute("data-flipping");
      el.removeEventListener("transitionend", cleanup);
    };
    el.addEventListener("transitionend", cleanup, { once: true });
    window.setTimeout(cleanup, FLIP_DURATION_MS + 60);
  }

  return targets.length;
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
    playFlipMorph(containerRef.current, captured);
  }, [containerRef, projection]);

  return { prepareFlip };
}
