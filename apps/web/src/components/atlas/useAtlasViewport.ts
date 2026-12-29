/**
 * Board viewport state: pan, zoom, fit, focus, and the first frame.
 *
 * Owns the canvas transform and the stage's measured size. Persisted card
 * offsets and pointer gestures live in their own hooks; this one only answers
 * "where is the camera".
 */

import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { Dispatch, RefObject, SetStateAction } from "react";

import { cardWidthFor, type AtlasCardMetrics } from "./atlasProjection";
import type {
  AtlasFramingBounds,
  AtlasPosition,
  AtlasTreeAnchor,
  AtlasView,
} from "../workAtlasLayout";
import {
  INITIAL_ATLAS_VIEW,
  MAX_SCALE,
  NARROW_STAGE_WIDTH,
  centerOnWorldPoint,
  clampViewToBounds,
  fitWholeAtlas as fitBounds,
  initialAtlasView as initialBounds,
  panBy,
  safeAreaCenter,
  scaleAroundPoint,
  wheelZoomFactor,
} from "./atlasViewport";
import type { AtlasViewportSize } from "./atlasViewport";

// Scope the clearance to the two automatic camera actions. Neither table
// layout nor card metrics should change when the operator opens a reader.
function dockFrame<T extends unknown[]>(
  frame: (width: number, height: number, ...rest: T) => AtlasView,
) {
  return (width: number, height: number, ...rest: T) => {
    const top = 56;
    const bottom = width < 860 ? (width <= 720 ? 36 : 58) : 12;
    const view = frame(width, Math.max(1, height - top - bottom), ...rest);
    return { ...view, panY: view.panY + top };
  };
}
const fitWholeAtlas = dockFrame(fitBounds);
const initialAtlasView = dockFrame(initialBounds);

export interface CameraBookmark extends AtlasViewportSize {
  scope: string;
  view: AtlasView;
}

interface UseAtlasViewportArgs {
  readonly camera?: RefObject<CameraBookmark | null>;
  readonly viewport: AtlasViewportSize;
  readonly layoutReady: boolean;
  readonly stageRef: RefObject<HTMLElement | null>;
  readonly bounds: AtlasFramingBounds | null;
  readonly focusPosition?: AtlasPosition;
  readonly anchors: readonly AtlasTreeAnchor[];
  readonly metrics: AtlasCardMetrics;
  readonly positions: ReadonlyMap<string, AtlasPosition>;
  readonly selectedTaskId: string | null;
  /**
   * Anything that should re-frame the automatic camera: the workspace scope and
   * the status filter. A change means "show me this new set", so the frame is
   * recomputed even though the stage itself did not resize.
   */
  readonly scopeKey: string;
}

interface AtlasViewport {
  readonly view: AtlasView;
  readonly setView: Dispatch<SetStateAction<AtlasView>>;
  readonly animating: boolean;
  readonly cancelCameraAnimation: () => void;
  readonly fit: (animate?: boolean) => void;
  readonly focusSelected: () => void;
  readonly resetZoom: () => void;
  readonly zoomTo: (resolve: (scale: number) => number) => void;
  /** Smoothly pan/zoom so one world point is centered at `scale`. */
  readonly flyTo: (worldX: number, worldY: number, scale?: number) => void;
}

const CAMERA_ANIM_MS = 180;

function reducedMotion(): boolean {
  return (
    typeof window !== "undefined" &&
    typeof window.matchMedia === "function" &&
    window.matchMedia("(prefers-reduced-motion: reduce)").matches
  );
}

// Commands read the live stage even before ResizeObserver fires. A hidden
// stage cannot supply an anchor for a camera move.
function stageSize(element: HTMLElement | null): AtlasViewportSize | null {
  if (!element) return null;
  const { clientWidth: width, clientHeight: height } = element;
  return width > 0 && height > 0 ? { width, height } : null;
}

export function useStageSize(stageRef: RefObject<HTMLElement | null>, textProbe: RefObject<HTMLElement | null>) {
  const [enlargedText, setEnlargedText] = useState(false);
  const [viewport, setViewport] = useState<AtlasViewportSize>({ width: 0, height: 0 });
  useLayoutEffect(() => {
    const element = stageRef.current;
    if (!element) return;
    const probe = textProbe.current;
    const update = (): void => {
      if (probe) {
        const baseline = parseFloat(getComputedStyle(probe).getPropertyValue("--type-body"));
        setEnlargedText(probe.offsetWidth >= baseline * 1.5);
      }
      const width = element.clientWidth, height = element.clientHeight;
      setViewport(prev => prev.width === width && prev.height === height ? prev : { width, height });
    };
    update();
    if (typeof ResizeObserver === "undefined") {
      window.addEventListener("resize", update);
      return () => window.removeEventListener("resize", update);
    }
    const observer = new ResizeObserver(update);
    observer.observe(element);
    if (probe) observer.observe(probe);
    return () => observer.disconnect();
  }, [stageRef, textProbe]);

  return { viewport, enlargedText };
}

export function useAtlasViewport({
  camera,
  viewport,
  layoutReady,
  stageRef,
  bounds,
  focusPosition,
  anchors,
  metrics,
  positions,
  selectedTaskId,
  scopeKey,
}: UseAtlasViewportArgs): AtlasViewport {
  // A clamped/no-op gesture must not silently turn Fit into a manual camera.
  const [{ view, framing }, setCamera] = useState<{
    view: AtlasView;
    framing: "initial" | "fit" | "manual";
  }>({ view: INITIAL_ATLAS_VIEW, framing: "initial" });
  const [animating, setAnimating] = useState(false);
  const animTimerRef = useRef<number | null>(null);
  /** Stage size the last automatic frame was computed for. */
  const framedSizeRef = useRef<AtlasViewportSize | null>(null);
  const framedTileCount = useRef(0);
  const scopeKeyRef = useRef(scopeKey);

  const cancelCameraAnimation = useCallback(() => {
    if (animTimerRef.current !== null) {
      window.clearTimeout(animTimerRef.current);
      animTimerRef.current = null;
      setAnimating(false);
    }
  }, []);

  const animateCamera = useCallback(() => {
    if (reducedMotion()) {
      cancelCameraAnimation();
      return;
    }
    if (animTimerRef.current !== null) {
      window.clearTimeout(animTimerRef.current);
    }
    setAnimating(true);
    animTimerRef.current = window.setTimeout(() => {
      animTimerRef.current = null;
      setAnimating(false);
    }, CAMERA_ANIM_MS);
  }, [cancelCameraAnimation]);

  useEffect(
    () => () => {
      if (animTimerRef.current !== null) {
        window.clearTimeout(animTimerRef.current);
      }
    },
    [],
  );

  /**
   * The public setter: every call from outside this hook is a pan, a zoom, or
   * a minimap jump. Direct gestures cancel any in-flight programmatic camera
   * transition so pointer/wheel stays 1:1 immediate.
   */
  const setView = useCallback(
    (update: SetStateAction<AtlasView>, animate = false) => {
      if (!bounds) return;
      if (animate) animateCamera();
      else cancelCameraAnimation();
      setCamera(previous => {
        const from = previous.view;
        const next = typeof update === "function" ? update(from) : update;
        const result = viewport.width && viewport.height ? clampViewToBounds(next, bounds, viewport) : next;
        if (result.panX === from.panX && result.panY === from.panY && result.scale === from.scale) return previous;
        return { view: result, framing: "manual" };
      });
    },
    [animateCamera, bounds, cancelCameraAnimation, viewport],
  );

  const fit = useCallback((animate = true) => {
    const size = stageSize(stageRef.current);
    if (!size || !bounds) return;
    framedSizeRef.current = size;
    if (animate) animateCamera();
    else cancelCameraAnimation();
    setCamera({ view: fitWholeAtlas(size.width, size.height, bounds), framing: "fit" });
  }, [animateCamera, bounds, cancelCameraAnimation, stageRef]);

  const focusSelected = useCallback(() => {
    if (selectedTaskId === null) return;
    const position = positions.get(selectedTaskId);
    const size = stageSize(stageRef.current);
    if (!position || !size) return;
    setView(previous => centerOnWorldPoint(
      previous,
      position.x + cardWidthFor(metrics, selectedTaskId) / 2,
      position.y + metrics.standardHeight / 2,
      size.width,
      size.height,
    ), true);
  }, [metrics, positions, selectedTaskId, setView, stageRef]);

  /** Zoom around the usable viewport safe-area center; `resolve` receives current scale. */
  const zoomTo = useCallback(
    (resolve: (scale: number) => number) => {
      const size = stageSize(stageRef.current);
      if (!size) return;
      const anchor = safeAreaCenter(size);
      setView(previous => {
        const next = scaleAroundPoint(previous, anchor.x, anchor.y, resolve(previous.scale));
        if (size.width > NARROW_STAGE_WIDTH || metrics.widths || (next.scale < previous.scale && next.scale !== 1)) return next;
        // Zooming into a gutter can leave a phone showing two card edges.
        // Prefer the selection; otherwise anchor to the closest visible card.
        let target = selectedTaskId ? positions.get(selectedTaskId) : undefined;
        if (!target) {
          let nearest = Infinity;
          for (const pos of positions.values()) {
            const x = (pos.x + metrics.width / 2) * previous.scale + previous.panX;
            const y = (pos.y + metrics.standardHeight / 2) * previous.scale + previous.panY;
            const distance = Math.hypot(x - anchor.x, y - anchor.y);
            if (distance < nearest) { nearest = distance; target = pos; }
          }
        }
        return target ? centerOnWorldPoint(next, target.x + metrics.width / 2, target.y + metrics.standardHeight / 2,
          size.width, size.height) : next;
      }, true);
    },
    [metrics, positions, selectedTaskId, setView, stageRef],
  );

  const resetZoom = useCallback(() => zoomTo(() => 1), [zoomTo]);

  /**
   * Fly-to: one animated camera move, owned by the canvas via CSS transitions
   * on the world transform. Records the gesture camera so a stage resize will
   * not undo the operator's chosen frame.
   */
  const flyTo = useCallback(
    (worldX: number, worldY: number, targetScale?: number) => {
      const size = stageSize(stageRef.current);
      if (!size) return;
      setView(previous => centerOnWorldPoint(
        { ...previous, scale: Math.min(MAX_SCALE, targetScale ?? previous.scale) }, worldX, worldY, size.width, size.height,
      ), true);
    },
    [setView, stageRef],
  );

  useEffect(() => {
    const element = stageRef.current;
    if (!element || !bounds) return;
    const onWheel = (event: WheelEvent): void => {
      if (element.classList.contains("atlas-stage-compact")) return;
      const zoom = event.ctrlKey || event.metaKey;
      const list = event.target instanceof Element && event.target.closest(".card-step-list");
      if (!zoom && list && list.scrollHeight > list.clientHeight) return;
      event.preventDefault();
      const { deltaMode, deltaX, deltaY } = event;
      const pixels = (delta: number, page: number) => delta * (deltaMode === 1 ? 16 : deltaMode === 2 ? page : 1);
      if (zoom) {
        if (!deltaY) return;
        const rect = element.getBoundingClientRect();
        const pointerX = event.clientX - rect.left;
        const pointerY = event.clientY - rect.top;
        const factor = wheelZoomFactor(pixels(deltaY, viewport.height));
        setView(previous => scaleAroundPoint(previous, pointerX, pointerY, previous.scale * factor));
        return;
      }
      // Preserve diagonal trackpad motion. Shift maps vertical input to the horizontal page.
      const dx = pixels(event.shiftKey ? deltaY || deltaX : deltaX, viewport.width);
      const dy = event.shiftKey ? 0 : pixels(deltaY, viewport.height);
      if (dx || dy) setView(previous => panBy(previous, -dx, -dy));
    };
    element.addEventListener("wheel", onWheel, { passive: false });
    return () => element.removeEventListener("wheel", onWheel);
  }, [bounds, setView, stageRef, viewport]);

  useLayoutEffect(() => {
    // A different scope or an emptied graph invalidates the previous frame,
    // even when the next board has exactly the same stage dimensions.
    if (scopeKeyRef.current !== scopeKey || !bounds) {
      scopeKeyRef.current = scopeKey;
      framedSizeRef.current = null;
      if (camera) camera.current = null;
      cancelCameraAnimation();
    }
    if (!layoutReady || !bounds) return;
    const { width, height } = viewport;
    if (!width || !height) return;
    const previous = framedSizeRef.current;
    // Tiles redistribute the available stage when the number of cards changes.
    // A manual camera stays owned by the operator until the next Fit.
    const countChanged = !!metrics.widths && framedTileCount.current !== positions.size;
    framedTileCount.current = positions.size;
    if (previous?.width === width && previous.height === height && (!countChanged || framing === "manual")) return;
    framedSizeRef.current = viewport;
    const last = camera?.current;
    if (!previous && last?.scope === scopeKey && last.width === width && last.height === height) {
      setCamera({ view: clampViewToBounds(last.view, bounds, viewport), framing: "manual" });
    } else if (previous && (framing === "manual" ||
      (framing === "initial" && previous.width === width && !metrics.widths))) {
      // Resizing History changes the available height, not the reading zoom.
      // Only move a visible selection if the new lower edge would cut it off.
      setCamera(current => {
        let adjusted = clampViewToBounds(current.view, bounds, viewport);
        const selected = selectedTaskId && positions.get(selectedTaskId);
        if (selected && previous.height > height) {
          const top = adjusted.panY + selected.y * adjusted.scale;
          if (top >= 0 && top < previous.height) {
            const shift = Math.min(top - (width <= 640 ? 104 : 56), top + metrics.standardHeight * adjusted.scale + 64 - height);
            if (shift > 0) adjusted = panBy(adjusted, 0, -shift);
          }
        }
        return adjusted === current.view ? current : { ...current, view: adjusted };
      });
    } else if (previous && framing === "fit") {
      setCamera({ view: fitWholeAtlas(width, height, bounds), framing: "fit" });
    } else {
      setCamera({ view: initialAtlasView(width, height, bounds, anchors, positions, focusPosition), framing: "initial" });
    }
  }, [anchors, bounds, camera, cancelCameraAnimation, focusPosition, framing, layoutReady, metrics, positions, scopeKey, selectedTaskId, viewport]);

  // Keep just the previous Topology camera, never the tasks or a browser preference.
  useLayoutEffect(() => {
    if (camera && layoutReady && bounds && viewport.width && viewport.height) {
      camera.current = { ...viewport, view, scope: scopeKey };
    }
  }, [bounds, camera, layoutReady, scopeKey, view, viewport]);

  return useMemo(
    () => ({
      view,
      setView,
      animating,
      cancelCameraAnimation,
      fit,
      focusSelected,
      resetZoom,
      zoomTo,
      flyTo,
    }),
    [animating, cancelCameraAnimation, fit, flyTo, focusSelected, resetZoom, setView, view, zoomTo],
  );
}
